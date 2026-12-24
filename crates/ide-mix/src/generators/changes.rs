//! What a generator changed, and applying and undoing it (ADRs 0512, 0514).
//!
//! - **Capture** ([`ChangeSet::capture`]): after the run, every scratch file whose stat
//!   differs from what the mirror recorded is read and compared with the project's bytes;
//!   new files and removed files are listed too. The project file must still have the stat
//!   it had when it was copied, or the change is marked [`ConflictReason::ChangedDuringPreview`]
//!   (the generator saw an older version).
//! - **Apply** ([`ChangeSet::apply`]): every included file is checked first (an edited or
//!   deleted file must still hold exactly the preview's `before`; a new file must not
//!   exist); then the preview's `after` bytes are written, each through a temporary file
//!   and a rename. Nothing is generated again, so timestamps (migrations) and anything
//!   random are the ones shown. A failed write rolls back the files already written.
//! - **Undo** ([`Applied::undo`]): one step for the whole generation. Each file that is
//!   still exactly what apply wrote gets its `before` back; files apply created are
//!   deleted, and the folders it created are removed when empty. A file changed since is
//!   left alone and reported (the rule of ADR 0313).

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::scratch::{Scratch, walk};

/// What happened to a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeKind {
    /// New.
    Created,
    /// Edited.
    Modified,
    /// Removed.
    Deleted,
}

/// One changed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    /// Path relative to the project, with `/`.
    pub rel: String,
    /// What happened.
    pub kind: ChangeKind,
    /// The project's bytes (none for a new file).
    pub before: Option<Arc<[u8]>>,
    /// The generator's bytes (none for a removed file).
    pub after: Option<Arc<[u8]>>,
    /// A new file the generator made executable (Unix).
    pub executable: bool,
}

/// Why a file cannot be applied (or undone) as previewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictReason {
    /// Its content on disk is not the preview's `before` (or, for undo, not what apply
    /// wrote).
    ChangedOnDisk,
    /// It was removed since.
    Missing,
    /// A file the generator creates exists now.
    Exists,
    /// The project file changed while the generator ran: preview again.
    ChangedDuringPreview,
    /// Open in the editor with unsaved changes (set by the GUI).
    Unsaved,
}

impl ConflictReason {
    /// A short phrase for the list.
    pub fn describe(&self) -> &'static str {
        match self {
            Self::ChangedOnDisk => "changed on disk since the preview",
            Self::Missing => "deleted since the preview",
            Self::Exists => "now exists",
            Self::ChangedDuringPreview => "changed while the generator ran",
            Self::Unsaved => "has unsaved changes in the editor",
        }
    }
}

/// A file and why it conflicts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// Relative path.
    pub rel: String,
    /// Why.
    pub reason: ConflictReason,
}

/// Why apply or undo did not complete.
#[derive(Debug)]
pub enum ApplyError {
    /// Nothing was written: these files are not as expected.
    Conflicts(Vec<Conflict>),
    /// A write failed; the files written before it were restored (`rolled_back`), or
    /// restoring failed too.
    Io {
        /// The file.
        rel: String,
        /// The error.
        error: io::Error,
        /// Whether everything written before was put back.
        rolled_back: bool,
    },
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflicts(c) if c.len() == 1 => {
                write!(f, "{} {}", c[0].rel, c[0].reason.describe())
            }
            Self::Conflicts(c) => write!(f, "{} files changed since the preview", c.len()),
            Self::Io {
                rel,
                error,
                rolled_back,
            } => {
                write!(f, "writing {rel} failed: {error}")?;
                if *rolled_back {
                    f.write_str(" (nothing was changed)")
                } else {
                    f.write_str(" (some files could not be restored)")
                }
            }
        }
    }
}

/// Everything a preview changed, sorted by path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeSet {
    /// The project.
    pub root: PathBuf,
    /// The changes.
    pub files: Vec<FileChange>,
    /// Paths the generator touched that changed in the project while it ran.
    pub stale: Vec<String>,
    /// Symbolic links the generator made or changed (not applied).
    pub skipped: Vec<String>,
}

/// A generator's edit of a file whose line breaks are all CRLF, with the lines it added
/// made CRLF too (JB-14, ADR 1112): generators insert `\n` lines, and a file of mixed
/// line endings is what Windows users then commit. Only text (UTF-8) is touched, and a
/// file that already mixes them is left as the generator wrote it.
fn keep_crlf(before: &[u8], after: Vec<u8>) -> Vec<u8> {
    let bare = |b: &[u8]| {
        b.iter()
            .enumerate()
            .filter(|&(i, &c)| c == b'\n' && (i == 0 || b[i - 1] != b'\r'))
            .count()
    };
    let crlf = before.contains(&b'\n') && bare(before) == 0;
    let added = bare(&after);
    if !crlf
        || added == 0
        || std::str::from_utf8(before).is_err()
        || std::str::from_utf8(&after).is_err()
    {
        return after;
    }
    let mut out = Vec::with_capacity(after.len() + added);
    for (i, &c) in after.iter().enumerate() {
        if c == b'\n' && (i == 0 || after[i - 1] != b'\r') {
            out.push(b'\r');
        }
        out.push(c);
    }
    out
}

fn read_opt(p: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes generator and refactoring output through the one safe writer (ADR 1070): a
/// temporary file next to the link's target, `fsync`, rename; the target's mode, owner and
/// links are kept, a read-only file is refused, and a write that cannot finish leaves the
/// file as it was. `executable` applies to new files only.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8], executable: bool) -> io::Result<()> {
    let opts = ide_write::Options::new("iridis-gen").executable(executable);
    ide_write::write(path, bytes, &opts).map(|_| ())
}

#[cfg(unix)]
fn is_executable(m: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    false
}

impl ChangeSet {
    /// Compares the scratch copy with what was mirrored into it (after the generator ran).
    /// Reads only files whose stat changed, and the project's version of those.
    pub fn capture(scratch: &Scratch) -> io::Result<ChangeSet> {
        let dir = scratch.dir();
        let root = scratch.project();
        let now = walk(dir)?;
        let mut set = ChangeSet {
            root: root.to_path_buf(),
            ..ChangeSet::default()
        };
        // The project file still has the stat it was copied with: read it as `before`.
        let project_before = |rel: &str, len: u64, mtime| -> io::Result<Option<Vec<u8>>> {
            let p = root.join(rel);
            let b = read_opt(&p)?;
            let m = fs::symlink_metadata(&p).ok();
            let same = b.as_ref().is_some_and(|b| b.len() as u64 == len)
                && m.as_ref()
                    .is_some_and(|m| m.len() == len && m.modified().ok() == mtime);
            Ok(if same { b } else { None })
        };
        for (rel, meta) in &now.files {
            let base = scratch.base.get(rel);
            if meta.file_type().is_symlink() {
                let changed = base.is_none_or(|b| {
                    b.scratch_len != meta.len() || b.scratch_mtime != meta.modified().ok()
                });
                if changed {
                    set.skipped.push(rel.clone());
                }
                continue;
            }
            match base {
                Some(b)
                    if b.scratch_len == meta.len() && b.scratch_mtime == meta.modified().ok() => {}
                Some(b) => {
                    let after = fs::read(dir.join(rel))?;
                    match project_before(rel, b.len, b.mtime)? {
                        Some(before) if before == after => {}
                        Some(before) => set.files.push(FileChange {
                            rel: rel.clone(),
                            kind: ChangeKind::Modified,
                            after: Some(keep_crlf(&before, after).into()),
                            before: Some(before.into()),
                            executable: false,
                        }),
                        None => set.stale.push(rel.clone()),
                    }
                }
                None => {
                    let after = fs::read(dir.join(rel))?;
                    if fs::symlink_metadata(root.join(rel)).is_ok() {
                        set.stale.push(rel.clone());
                        continue;
                    }
                    set.files.push(FileChange {
                        rel: rel.clone(),
                        kind: ChangeKind::Created,
                        before: None,
                        after: Some(after.into()),
                        executable: is_executable(meta),
                    });
                }
            }
        }
        for (rel, b) in &scratch.base {
            if now.files.contains_key(rel) {
                continue;
            }
            match project_before(rel, b.len, b.mtime)? {
                Some(before) => set.files.push(FileChange {
                    rel: rel.clone(),
                    kind: ChangeKind::Deleted,
                    before: Some(before.into()),
                    after: None,
                    executable: false,
                }),
                None => set.stale.push(rel.clone()),
            }
        }
        set.files.sort_by(|a, b| a.rel.cmp(&b.rel));
        set.stale.sort();
        Ok(set)
    }

    /// Counts: new, edited, removed.
    pub fn counts(&self) -> (usize, usize, usize) {
        let n = |k| self.files.iter().filter(|f| f.kind == k).count();
        (
            n(ChangeKind::Created),
            n(ChangeKind::Modified),
            n(ChangeKind::Deleted),
        )
    }

    /// Whether there is nothing to apply.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The change for `rel`.
    pub fn get(&self, rel: &str) -> Option<&FileChange> {
        self.files.iter().find(|f| f.rel == rel)
    }

    /// This change set with one more edit to a text file: `edit` gets the file as the
    /// change would leave it (the generator's version when it changed the file, else the
    /// project's) and returns the new text, or `None` to leave it. The result is what
    /// apply writes, so the preview shows the edit (the routes of a post-step, ADR 0515).
    /// Reads the project file when the generator did not touch it.
    pub fn with_edit(
        &self,
        rel: &str,
        edit: impl FnOnce(&str) -> Option<String>,
    ) -> io::Result<Option<ChangeSet>> {
        let mut set = self.clone();
        let (current, at) = match set.files.iter().position(|f| f.rel == rel) {
            Some(i) => match &set.files[i].after {
                Some(a) => (a.to_vec(), Some(i)),
                None => return Ok(None),
            },
            None => match read_opt(&self.root.join(rel))? {
                Some(b) => (b, None),
                None => return Ok(None),
            },
        };
        let Ok(text) = std::str::from_utf8(&current) else {
            return Ok(None);
        };
        let Some(new) = edit(text).filter(|n| n != text) else {
            return Ok(None);
        };
        let after: Arc<[u8]> = new.into_bytes().into();
        match at {
            Some(i) => set.files[i].after = Some(after),
            None => {
                set.files.push(FileChange {
                    rel: rel.to_owned(),
                    kind: ChangeKind::Modified,
                    before: Some(current.into()),
                    after: Some(after),
                    executable: false,
                });
                set.files.sort_by(|a, b| a.rel.cmp(&b.rel));
            }
        }
        Ok(Some(set))
    }

    /// The files that are not as the preview expects, among those not in `exclude`
    /// (reads each). Changes made while the generator ran conflict too.
    pub fn check(&self, exclude: &BTreeSet<String>) -> Vec<Conflict> {
        let mut out = Vec::new();
        for rel in &self.stale {
            if !exclude.contains(rel) {
                out.push(Conflict {
                    rel: rel.clone(),
                    reason: ConflictReason::ChangedDuringPreview,
                });
            }
        }
        for f in self.files.iter().filter(|f| !exclude.contains(&f.rel)) {
            let p = self.root.join(&f.rel);
            let reason = match f.kind {
                ChangeKind::Created => fs::symlink_metadata(&p)
                    .is_ok()
                    .then_some(ConflictReason::Exists),
                ChangeKind::Modified | ChangeKind::Deleted => match read_opt(&p) {
                    Ok(None) => Some(ConflictReason::Missing),
                    Ok(Some(cur)) if Some(cur.as_slice()) == f.before.as_deref() => None,
                    Ok(Some(_)) | Err(_) => Some(ConflictReason::ChangedOnDisk),
                },
            };
            if let Some(reason) = reason {
                out.push(Conflict {
                    rel: f.rel.clone(),
                    reason,
                });
            }
        }
        out.sort_by(|a, b| a.rel.cmp(&b.rel));
        out
    }

    /// Writes the preview's bytes for every file not in `exclude`, or nothing (see the
    /// module docs). Blocking: run it on a worker.
    pub fn apply(&self, exclude: &BTreeSet<String>) -> Result<Applied, ApplyError> {
        let conflicts = self.check(exclude);
        if !conflicts.is_empty() {
            return Err(ApplyError::Conflicts(conflicts));
        }
        let mut done = Applied {
            root: self.root.clone(),
            files: Vec::new(),
            dirs: Vec::new(),
        };
        for f in self.files.iter().filter(|f| !exclude.contains(&f.rel)) {
            let p = self.root.join(&f.rel);
            let r = (|| -> io::Result<()> {
                match &f.after {
                    Some(after) => {
                        if let Some(parent) = p.parent() {
                            create_dirs(parent, &mut done.dirs)?;
                        }
                        if f.kind == ChangeKind::Created && fs::symlink_metadata(&p).is_ok() {
                            return Err(io::Error::new(
                                io::ErrorKind::AlreadyExists,
                                "the file appeared while applying",
                            ));
                        }
                        write_atomic(&p, after, f.executable)
                    }
                    None => fs::remove_file(&p),
                }
            })();
            match r {
                Ok(()) => done.files.push(AppliedFile {
                    rel: f.rel.clone(),
                    before: f.before.clone(),
                    after: f.after.clone(),
                    executable: f.executable,
                }),
                Err(error) => {
                    let rolled_back = done.revert_all();
                    return Err(ApplyError::Io {
                        rel: f.rel.clone(),
                        error,
                        rolled_back,
                    });
                }
            }
        }
        Ok(done)
    }
}

/// Creates `dir` and missing parents, recording each one created (parents first).
fn create_dirs(dir: &Path, created: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut cur = dir;
    while fs::symlink_metadata(cur).is_err() {
        missing.push(cur.to_path_buf());
        match cur.parent() {
            Some(p) => cur = p,
            None => break,
        }
    }
    for d in missing.into_iter().rev() {
        fs::create_dir(&d)?;
        created.push(d);
    }
    Ok(())
}

/// A file apply wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedFile {
    /// Relative path.
    pub rel: String,
    /// What it held before (none: apply created it).
    pub before: Option<Arc<[u8]>>,
    /// What apply wrote (none: apply deleted it).
    pub after: Option<Arc<[u8]>>,
    executable: bool,
}

/// An applied generation: what undo needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The project.
    pub root: PathBuf,
    /// The files written, in order.
    pub files: Vec<AppliedFile>,
    /// Folders apply created, parents first.
    pub dirs: Vec<PathBuf>,
}

/// What undo did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoReport {
    /// Files given back their old content (or restored after a delete).
    pub restored: Vec<String>,
    /// Files apply had created, now deleted.
    pub removed: Vec<String>,
    /// Files left alone because they changed since apply.
    pub kept: Vec<Conflict>,
}

impl Applied {
    /// Paths written (relative).
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|f| f.rel.as_str())
    }

    /// Files that are no longer what apply left.
    pub fn undo_check(&self) -> Vec<Conflict> {
        let mut out = Vec::new();
        for f in &self.files {
            let cur = read_opt(&self.root.join(&f.rel));
            let ok = match (&cur, &f.after) {
                (Ok(None), None) => true,
                (Ok(Some(c)), Some(a)) => c.as_slice() == a.as_ref(),
                _ => false,
            };
            if !ok {
                out.push(Conflict {
                    rel: f.rel.clone(),
                    reason: match (&cur, &f.after) {
                        (Ok(None), Some(_)) => ConflictReason::Missing,
                        (Ok(Some(_)), None) => ConflictReason::Exists,
                        _ => ConflictReason::ChangedOnDisk,
                    },
                });
            }
        }
        out
    }

    /// Undoes the generation: restores every file still as apply left it. With
    /// `keep_changed` false, any changed file stops the undo before anything is written
    /// ([`ApplyError::Conflicts`]); with true, those files are kept and reported.
    pub fn undo(&self, keep_changed: bool) -> Result<UndoReport, ApplyError> {
        let kept = self.undo_check();
        if !kept.is_empty() && !keep_changed {
            return Err(ApplyError::Conflicts(kept));
        }
        let skip: BTreeSet<&str> = kept.iter().map(|c| c.rel.as_str()).collect();
        let mut report = UndoReport {
            kept: kept.clone(),
            ..UndoReport::default()
        };
        for f in self.files.iter().rev() {
            if skip.contains(f.rel.as_str()) {
                continue;
            }
            let p = self.root.join(&f.rel);
            let r = match &f.before {
                Some(b) => write_atomic(&p, b, f.executable),
                None => fs::remove_file(&p),
            };
            if let Err(error) = r {
                return Err(ApplyError::Io {
                    rel: f.rel.clone(),
                    error,
                    rolled_back: false,
                });
            }
            if f.before.is_some() {
                report.restored.push(f.rel.clone());
            } else {
                report.removed.push(f.rel.clone());
            }
        }
        for d in self.dirs.iter().rev() {
            // Only when empty: something else may have been put there since.
            let _ = fs::remove_dir(d);
        }
        report.restored.reverse();
        report.removed.reverse();
        Ok(report)
    }

    /// Puts back every file written so far (a failed apply). True if all were restored.
    fn revert_all(&self) -> bool {
        let mut ok = true;
        for f in self.files.iter().rev() {
            let p = self.root.join(&f.rel);
            let r = match &f.before {
                Some(b) => write_atomic(&p, b, f.executable),
                None => fs::remove_file(&p),
            };
            ok &= r.is_ok();
        }
        for d in self.dirs.iter().rev() {
            let _ = fs::remove_dir(d);
        }
        ok
    }

    /// The inverse as a change set, to apply again (redo) after an undo: the same files,
    /// expected to hold `before` again.
    pub fn redo_set(&self) -> ChangeSet {
        ChangeSet {
            root: self.root.clone(),
            files: self
                .files
                .iter()
                .map(|f| FileChange {
                    rel: f.rel.clone(),
                    kind: match (&f.before, &f.after) {
                        (None, _) => ChangeKind::Created,
                        (_, None) => ChangeKind::Deleted,
                        _ => ChangeKind::Modified,
                    },
                    before: f.before.clone(),
                    after: f.after.clone(),
                    executable: f.executable,
                })
                .collect(),
            stale: Vec::new(),
            skipped: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    /// VSC-02/03, JB-15 (ADR 1070): this writer goes through ide-write. A write that cannot
    /// finish (RLIMIT_FSIZE in a child, standing in for a full disk) leaves the file; a
    /// symbolic link is written through and kept; a read-only file is refused.
    #[cfg(unix)]
    #[test]
    fn safe_write_full_disk_keeps_the_file() {
        ide_write::fault::in_child(
            "generators::changes::tests::safe_write_full_disk_keeps_the_file",
            || {
                let d =
                    std::env::temp_dir().join(format!("hh-safe-gen-full-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&d);
                std::fs::create_dir_all(&d).unwrap();
                let p = d.join("big.ex");
                let original = vec![b'o'; 88_000];
                std::fs::write(&p, &original).unwrap();
                ide_write::fault::limit_file_size(32_768);
                let text = "n".repeat(90_000);
                let r = write_atomic(&p, text.as_bytes(), false);
                let now = std::fs::read(&p).unwrap();
                let _ = std::fs::remove_dir_all(&d);
                assert!(r.is_err(), "the write cannot fit");
                assert!(now == original, "the file is now {} bytes", now.len());
            },
        );
    }

    #[cfg(unix)]
    #[test]
    fn safe_write_symlink_and_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = std::env::temp_dir().join(format!("hh-safe-gen-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        let real = d.join("real/a.ex");
        std::fs::write(&real, "old\n").unwrap();
        let link = d.join("a.ex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let text = "new\n".to_owned();
        let r = write_atomic(&link, text.as_bytes(), false);
        assert!(r.is_ok());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new\n");
        let ro = d.join("ro.ex");
        std::fs::write(&ro, "ro\n").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
        let text = "changed\n".to_owned();
        let r = write_atomic(&ro, text.as_bytes(), false);
        let now = std::fs::read_to_string(&ro).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert!(r.is_err(), "a read-only file is refused");
        assert_eq!(now, "ro\n");
    }

    use super::*;
    use crate::testutil::TempDir;

    fn setup(d: &TempDir) -> (PathBuf, Scratch) {
        d.write("p/mix.exs", "mix\n");
        d.write("p/lib/a.ex", "a\n");
        d.write("p/lib/gone.ex", "gone\n");
        d.write("p/config/config.exs", "config\n");
        let p = d.path().join("p");
        let s = Scratch::prepare(&p, &d.path().join("cache"), "dev").unwrap();
        // The "generator".
        let w = s.dir();
        fs::create_dir_all(w.join("priv/repo/migrations")).unwrap();
        fs::write(w.join("priv/repo/migrations/20261219_x.exs"), "migration\n").unwrap();
        fs::write(w.join("lib/a.ex"), "a\nmore\n").unwrap();
        fs::remove_file(w.join("lib/gone.ex")).unwrap();
        // Rewritten with the same bytes: not a change.
        fs::write(w.join("config/config.exs"), "config\n").unwrap();
        (p, s)
    }

    /// JB-14 (ADR 1112): a generator that adds `\n` lines to a CRLF file (as most
    /// injectors do) is shown and applied with CRLF lines; LF and mixed files, new files and
    /// non-text are kept as the generator wrote them.
    #[test]
    fn a_generator_edit_of_a_crlf_file_adds_crlf_lines() {
        let d = TempDir::new("changes-crlf");
        d.write("p/mix.exs", "mix\n");
        d.write("p/lib/router.ex", "scope do\r\n  get :a\r\nend\r\n");
        d.write("p/lib/lf.ex", "scope do\n  get :a\nend\n");
        d.write("p/lib/mixed.ex", "scope do\r\n  get :a\nend\r\n");
        let p = d.path().join("p");
        let s = Scratch::prepare(&p, &d.path().join("cache"), "dev").unwrap();
        let w = s.dir();
        fs::write(
            w.join("lib/router.ex"),
            "scope do\r\n  get :a\r\n  get :b\n  get :c\nend\r\n",
        )
        .unwrap();
        fs::write(w.join("lib/lf.ex"), "scope do\n  get :a\n  get :b\nend\n").unwrap();
        fs::write(
            w.join("lib/mixed.ex"),
            "scope do\r\n  get :a\n  get :b\nend\r\n",
        )
        .unwrap();
        fs::write(w.join("lib/new.ex"), "new\n").unwrap();
        let set = ChangeSet::capture(&s).unwrap();
        let after = |rel: &str| {
            String::from_utf8(set.get(rel).unwrap().after.as_deref().unwrap().to_vec()).unwrap()
        };
        assert_eq!(
            after("lib/router.ex"),
            "scope do\r\n  get :a\r\n  get :b\r\n  get :c\r\nend\r\n"
        );
        assert_eq!(after("lib/lf.ex"), "scope do\n  get :a\n  get :b\nend\n");
        assert_eq!(
            after("lib/mixed.ex"),
            "scope do\r\n  get :a\n  get :b\nend\r\n"
        );
        assert_eq!(after("lib/new.ex"), "new\n");
        assert_eq!(
            keep_crlf(b"a\r\n\xff", b"a\r\nb\n\xff".to_vec()),
            b"a\r\nb\n\xff"
        );
        set.apply(&BTreeSet::new()).unwrap();
        assert_eq!(
            fs::read_to_string(p.join("lib/router.ex")).unwrap(),
            "scope do\r\n  get :a\r\n  get :b\r\n  get :c\r\nend\r\n"
        );
    }

    #[test]
    fn an_extra_edit_joins_the_change_set() {
        let d = TempDir::new("changes-edit");
        let (p, s) = setup(&d);
        let set = ChangeSet::capture(&s).unwrap();
        // A file the generator did not touch.
        let more = set
            .with_edit("mix.exs", |t| Some(format!("{t}routes\n")))
            .unwrap()
            .unwrap();
        let f = more.get("mix.exs").unwrap();
        assert_eq!(f.kind, ChangeKind::Modified);
        assert_eq!(f.before.as_deref(), Some(&b"mix\n"[..]));
        assert_eq!(f.after.as_deref(), Some(&b"mix\nroutes\n"[..]));
        // One it changed: the edit applies to its new text.
        let more = more
            .with_edit("lib/a.ex", |t| Some(t.replace("more", "most")))
            .unwrap()
            .unwrap();
        assert_eq!(
            more.get("lib/a.ex").unwrap().after.as_deref(),
            Some(&b"a\nmost\n"[..])
        );
        // No change, a deleted file, a missing one: nothing.
        assert!(
            more.with_edit("mix.exs", |t| Some(t.to_owned()))
                .unwrap()
                .is_none()
        );
        assert!(
            more.with_edit("lib/gone.ex", |_| Some("x".into()))
                .unwrap()
                .is_none()
        );
        assert!(
            more.with_edit("nope.ex", |_| Some("x".into()))
                .unwrap()
                .is_none()
        );
        let applied = more.apply(&BTreeSet::new()).unwrap();
        assert_eq!(fs::read(p.join("mix.exs")).unwrap(), b"mix\nroutes\n");
        applied.undo(false).unwrap();
        assert_eq!(fs::read(p.join("mix.exs")).unwrap(), b"mix\n");
    }

    #[test]
    fn capture_apply_undo_redo() {
        let d = TempDir::new("changes");
        let (p, s) = setup(&d);
        let set = ChangeSet::capture(&s).unwrap();
        let kinds: Vec<_> = set.files.iter().map(|f| (f.rel.as_str(), f.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("lib/a.ex", ChangeKind::Modified),
                ("lib/gone.ex", ChangeKind::Deleted),
                ("priv/repo/migrations/20261219_x.exs", ChangeKind::Created),
            ]
        );
        assert_eq!(set.counts(), (1, 1, 1));
        let applied = set.apply(&BTreeSet::new()).unwrap();
        // Byte-identical to the preview.
        for f in &set.files {
            assert_eq!(
                read_opt(&p.join(&f.rel)).unwrap().as_deref(),
                f.after.as_deref()
            );
        }
        // Applying again conflicts (the project is not `before` any more).
        assert!(matches!(
            set.apply(&BTreeSet::new()),
            Err(ApplyError::Conflicts(_))
        ));
        // One undo puts everything back and removes the new folders.
        let r = applied.undo(false).unwrap();
        assert_eq!(r.restored, ["lib/a.ex", "lib/gone.ex"]);
        assert_eq!(r.removed, ["priv/repo/migrations/20261219_x.exs"]);
        assert_eq!(fs::read_to_string(p.join("lib/a.ex")).unwrap(), "a\n");
        assert_eq!(fs::read_to_string(p.join("lib/gone.ex")).unwrap(), "gone\n");
        assert!(!p.join("priv").exists());
        // Redo is the same change applied again.
        let again = applied.redo_set().apply(&BTreeSet::new()).unwrap();
        assert_eq!(fs::read_to_string(p.join("lib/a.ex")).unwrap(), "a\nmore\n");
        assert_eq!(again.files.len(), 3);
    }

    #[test]
    fn conflicts_stop_apply_and_undo() {
        let d = TempDir::new("conflicts");
        let (p, s) = setup(&d);
        let set = ChangeSet::capture(&s).unwrap();
        fs::write(p.join("lib/a.ex"), "a\nuser edit\n").unwrap();
        fs::create_dir_all(p.join("priv/repo/migrations")).unwrap();
        fs::write(p.join("priv/repo/migrations/20261219_x.exs"), "theirs").unwrap();
        let Err(ApplyError::Conflicts(c)) = set.apply(&BTreeSet::new()) else {
            panic!("expected conflicts");
        };
        assert_eq!(
            c,
            [
                Conflict {
                    rel: "lib/a.ex".into(),
                    reason: ConflictReason::ChangedOnDisk
                },
                Conflict {
                    rel: "priv/repo/migrations/20261219_x.exs".into(),
                    reason: ConflictReason::Exists
                },
            ]
        );
        // Nothing was written.
        assert!(p.join("lib/gone.ex").is_file());
        // Excluding the conflicting files applies the rest.
        let ex: BTreeSet<String> = c.iter().map(|c| c.rel.clone()).collect();
        let applied = set.apply(&ex).unwrap();
        assert!(!p.join("lib/gone.ex").exists());
        // The user recreates the deleted file: undo refuses unless told to keep it.
        fs::write(p.join("lib/gone.ex"), "mine").unwrap();
        assert!(matches!(applied.undo(false), Err(ApplyError::Conflicts(_))));
        let r = applied.undo(true).unwrap();
        assert_eq!(r.kept.len(), 1);
        assert_eq!(fs::read_to_string(p.join("lib/gone.ex")).unwrap(), "mine");
    }

    #[test]
    fn a_project_edit_during_the_run_is_stale() {
        let d = TempDir::new("stale");
        let (p, s) = setup(&d);
        // The user edits a file the generator also edits, while it runs.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(p.join("lib/a.ex"), "b\n").unwrap();
        let set = ChangeSet::capture(&s).unwrap();
        assert_eq!(set.stale, ["lib/a.ex"]);
        assert!(set.get("lib/a.ex").is_none());
        let c = set.check(&BTreeSet::new());
        assert_eq!(c[0].reason, ConflictReason::ChangedDuringPreview);
    }
}
