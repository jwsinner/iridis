//! Tree snapshots saved across opens (ticket P-03, ADR 0301).
//!
//! On close the tree is written to the user cache directory; on the next open it is read
//! back and *validated* instead of walked again: a [`ChangeSource`] names the directories
//! that changed while the IDE was closed, and only those are re-listed
//! ([`ProjectTree::refresh`]). The result equals a cold walk (`tests/warm_open.rs`).
//!
//! Change sources:
//!
//! | Backend | Platform | How | Status |
//! |---|---|---|---|
//! | [`Restat`] | all (the Linux backend and the portable fallback) | `stat` every walked directory, compare with the [`DirStamp`] taken when it was listed | tested |
//! | FSEvents event-ID replay | macOS | — | follow-up (ADR 0301) |
//! | NTFS USN journal | Windows | — | follow-up (ADR 0301) |
//!
//! A journal backend returns [`Changes::Gap`] when it cannot account for the time the IDE
//! was closed (journal wrapped, recreated, or a different volume); the caller then walks.
//!
//! Validation rules (why re-stat is enough):
//! - A directory's listing changes only with an entry added, removed or renamed, which
//!   sets the directory's mtime (POSIX, APFS, NTFS); the inode and ctime catch a
//!   directory replaced by another or its mtime set back.
//! - The stamp is taken with `fstat` on the open directory *before* it is read, so a
//!   change during the listing makes the stamp stale, never the listing.
//! - A stamp taken within [`crate::tree::RACY_NS`] of the directory's last change is never
//!   trusted (a change in the same clock tick may not move the mtime).
//! - Editing an ignore file in place does not touch its directory, so each ignore file is
//!   re-read and its digest compared; a different digest refreshes that directory deeply.
//! - Rules above the root (`info/exclude`, global excludes, ignore files of parent
//!   directories), the walk options and the format are part of the key: any change walks.
//!
//! File format (one file per root, `<dir>/<xxh3-128 of the root path>.tree`,
//! little-endian, checked as a whole before anything in it is used; depcache's
//! conventions, ADR 0260):
//!
//! ```text
//! header (64 bytes)
//!   0  magic   b"IRIDTREE"
//!   8  format  u32   FORMAT
//!  12  zero    u32
//!  16  key     [u8; 16]  xxh3-128 of root, options, repository rules and format
//!  32  zero    [u8; 16]
//!  48  len     u64   payload length
//!  56  check   u64   xxh3-64 of the payload
//! payload
//!   entries, next_id, loaded, rules, stamps, name_bytes, skipped, journal kind,
//!   has root stamp, zero                                       (10 × u32)
//!   journal cursor                                             (24 bytes)
//!   root stamp: mtime i64, ctime i64, ino u64, racy u64         (32 bytes)
//!   per entry: id u32, name end u32, depth u16, is_dir u8, flags u8      (12 bytes)
//!   per stamp: entry u32, zero u32, mtime i64, ctime i64, ino u64, racy u64 (40 bytes)
//!   per loaded directory: id u32
//!   per ignore file: directory id u32, file u32 (0 .gitignore, 1 .ignore), digest u64
//!   names (UTF-8)
//! ```
//!
//! A short file, a wrong magic, format or key, a checksum mismatch, or entries that do not
//! form a valid pre-order tree (depths, duplicate or out-of-range IDs, bad names, stamps
//! out of order) reject the file: it is deleted and the project walked.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

use crate::ignore::{GlobalExcludes, IgnoreFile, RepoRules};
use crate::sys;
use crate::tree::{DirStamp, Fresh, Node, Piece};
use crate::walk::{DirtyDir, EntryFlags, EntryId, ProjectTree, Refresh, WalkOptions};

/// Format revision; bump on any layout change.
pub const FORMAT: u32 = 1;
const MAGIC: &[u8; 8] = b"IRIDTREE";
const HEADER: usize = 64;
const COUNTS: usize = 40;
const JOURNAL: usize = 24;
const STAMP: usize = 32;
const ENTRY_REC: usize = 12;
const STAMP_REC: usize = 40;
const RULE_REC: usize = 16;
const IGNORE_NAMES: [&str; 2] = [".gitignore", ".ignore"];

/// A journal position saved with a snapshot, opaque to everything but its backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JournalCursor {
    /// Which backend wrote it (non-zero; each backend checks its own).
    pub kind: u32,
    /// The backend's position (for example a volume journal ID and a sequence number).
    pub data: [u8; JOURNAL],
}

/// What changed while the project was closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Changes {
    /// These directories (the rest is unchanged); `checked` is how many were examined.
    Dirs {
        /// Directories to refresh.
        dirty: Vec<DirtyDir>,
        /// Directories examined.
        checked: usize,
    },
    /// The source cannot tell (journal wrapped or reset, cursor from another volume): walk.
    Gap,
}

/// Names the directories of a saved tree that changed since it was saved.
pub trait ChangeSource {
    /// The position to save with a snapshot taken now (`None` for sources without a
    /// journal, such as [`Restat`]).
    fn cursor(&mut self, root: &Path) -> Option<JournalCursor>;

    /// The saved tree's directories that changed since `journal` (the cursor saved with
    /// it).
    fn changes(&mut self, tree: &ProjectTree, journal: Option<&JournalCursor>) -> Changes;
}

/// The portable source: `stat` every walked directory and compare it with the stamp taken
/// when it was listed. The Linux backend (no journal is readable without privileges there)
/// and the fallback everywhere else. Cost: one `stat` per walked directory, no reads.
#[derive(Clone, Copy, Debug, Default)]
pub struct Restat;

impl ChangeSource for Restat {
    fn cursor(&mut self, _root: &Path) -> Option<JournalCursor> {
        None
    }

    fn changes(&mut self, tree: &ProjectTree, _journal: Option<&JournalCursor>) -> Changes {
        // (path, saved stamp, directory, parent) of the root and every walked directory,
        // in pre-order.
        let mut jobs: Vec<(PathBuf, Option<DirStamp>, EntryId, EntryId)> = Vec::new();
        jobs.push((
            tree.root().to_path_buf(),
            tree.root_stamp,
            EntryId::ROOT,
            EntryId::ROOT,
        ));
        let mut path = tree.root().to_path_buf();
        let mut parents: Vec<EntryId> = Vec::new();
        tree.visit(|ix, e| {
            // `path` holds the current entry's parent.
            while parents.len() > e.depth as usize {
                path.pop();
                parents.pop();
            }
            if e.is_dir && !e.flags.contains(EntryFlags::UNLOADED) {
                path.push(tree.name(ix));
                let parent = parents.last().copied().unwrap_or(EntryId::ROOT);
                jobs.push((path.clone(), tree.dir_stamp(ix), e.id, parent));
                parents.push(e.id);
            }
            true
        });
        let verdicts = restat_all(&jobs);
        if verdicts[0] == Verdict::Gone {
            return Changes::Gap;
        }
        let mut dirty: Vec<DirtyDir> = jobs
            .iter()
            .zip(&verdicts)
            .filter_map(|((_, _, id, parent), v)| match v {
                Verdict::Current => None,
                Verdict::Changed => Some(*id),
                // Gone or no longer a directory: the parent's listing changed.
                Verdict::Gone => Some(*parent),
            })
            .map(|dir| DirtyDir {
                dir,
                mode: Refresh::Shallow,
            })
            .collect();
        dirty.sort_by_key(|d| d.dir);
        dirty.dedup();
        Changes::Dirs {
            dirty,
            checked: jobs.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Verdict {
    #[default]
    Current,
    Changed,
    Gone,
}

fn verdict(path: &Path, saved: Option<DirStamp>) -> Verdict {
    match (saved, sys::stamp_path(path)) {
        (Some(s), Some((now, true))) if s.still_current(&now) => Verdict::Current,
        (_, Some((_, true))) => Verdict::Changed,
        _ => Verdict::Gone,
    }
}

/// Directories per thread below which `stat`s stay on the calling thread.
const RESTAT_PER_THREAD: usize = 1024;

/// One verdict per job, the `stat`s spread over up to 8 threads (metadata lookups in the
/// page cache scale with cores; spawning costs more than a thousand of them).
fn restat_all(jobs: &[(PathBuf, Option<DirStamp>, EntryId, EntryId)]) -> Vec<Verdict> {
    let mut out = vec![Verdict::Current; jobs.len()];
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(jobs.len().div_ceil(RESTAT_PER_THREAD))
        .max(1);
    let per = jobs.len().div_ceil(threads);
    if threads == 1 {
        for (j, v) in jobs.iter().zip(out.iter_mut()) {
            *v = verdict(&j.0, j.1);
        }
        return out;
    }
    std::thread::scope(|s| {
        for (js, vs) in jobs.chunks(per).zip(out.chunks_mut(per)) {
            s.spawn(move || {
                for (j, v) in js.iter().zip(vs.iter_mut()) {
                    *v = verdict(&j.0, j.1);
                }
            });
        }
    });
    out
}

/// Saved trees in a directory. Cheap to create.
#[derive(Clone, Debug)]
pub struct TreeCache {
    dir: Option<PathBuf>,
}

impl Default for TreeCache {
    fn default() -> Self {
        TreeCache {
            dir: Self::default_dir(),
        }
    }
}

/// Why an open walked instead of using a saved tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColdReason {
    /// No cache directory.
    Disabled,
    /// No saved tree for this root, or one written with other options or rules.
    Missing,
    /// The saved tree was unreadable or invalid (deleted).
    Rejected,
    /// The change source could not account for the time closed.
    Gap,
}

/// How an open went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Saved tree validated; `dirty` directories re-listed out of `checked`.
    Warm {
        /// Directories examined.
        checked: usize,
        /// Directories re-listed.
        dirty: usize,
    },
    /// Walked.
    Cold(ColdReason),
}

/// A saved tree read back, not yet validated.
#[derive(Debug)]
pub struct Saved {
    /// The tree as saved (its ignore files re-read).
    pub tree: ProjectTree,
    /// The cursor saved with it.
    pub journal: Option<JournalCursor>,
    /// Directories whose ignore files differ from the saved digests (refresh deeply).
    pub rule_changes: Vec<DirtyDir>,
}

impl TreeCache {
    /// Saved trees in `dir` (`None` disables saving and loading).
    pub fn new(dir: Option<PathBuf>) -> TreeCache {
        TreeCache { dir }
    }

    /// `$XDG_CACHE_HOME/iridis/tree` or `~/.cache/iridis/tree` (Linux),
    /// `~/Library/Caches/Iridis/tree` (macOS), `%LOCALAPPDATA%\Iridis\cache\tree`
    /// (Windows): the dependency index cache's base (ADR 0260).
    pub fn default_dir() -> Option<PathBuf> {
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let base = if cfg!(windows) {
            var("LOCALAPPDATA").map(|p| p.join("Iridis").join("cache"))
        } else if cfg!(target_os = "macos") {
            var("HOME").map(|h| h.join("Library/Caches/Iridis"))
        } else {
            var("XDG_CACHE_HOME")
                .map(|p| p.join("iridis"))
                .or_else(|| var("HOME").map(|h| h.join(".cache/iridis")))
        };
        base.map(|b| b.join("tree"))
    }

    /// The directory, if enabled.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// The file for `root`.
    pub fn file(&self, root: &Path) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        let h = xxhash_rust::xxh3::xxh3_128(root.as_os_str().as_encoded_bytes());
        let mut name = String::with_capacity(37);
        for b in h.to_be_bytes() {
            name.push(hex(b >> 4));
            name.push(hex(b & 15));
        }
        name.push_str(".tree");
        Some(dir.join(name))
    }

    /// Writes `tree` (atomically: temporary file, then rename). Returns false, writing
    /// nothing, for a tree that cannot be validated later: truncated, or walked without
    /// [`WalkOptions::dir_stamps`].
    pub fn save(&self, tree: &ProjectTree, journal: Option<&JournalCursor>) -> io::Result<bool> {
        let Some(path) = self.file(tree.root()) else {
            return Ok(false);
        };
        let Some(bytes) = encode(tree, journal) else {
            return Ok(false);
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        write_atomic(&path, &bytes)?;
        Ok(true)
    }

    /// The saved tree for `root` walked with `opts` and `repo`, with its ignore files
    /// re-read. A file that fails any check is deleted.
    pub fn load(
        &self,
        root: &Path,
        opts: &WalkOptions,
        repo: Option<Arc<RepoRules>>,
    ) -> Result<Saved, ColdReason> {
        let path = self.file(root).ok_or(ColdReason::Disabled)?;
        let bytes = fs::read(&path).map_err(|_| ColdReason::Missing)?;
        let key = key(root, opts, repo.as_deref());
        match decode(&bytes, &key, root, opts, repo) {
            Ok(s) => Ok(s),
            Err(Reject::Key) => Err(ColdReason::Missing),
            Err(Reject::Invalid) => {
                let _ = fs::remove_file(&path);
                Err(ColdReason::Rejected)
            }
        }
    }

    /// Opens `root` from its saved tree when one validates (see the module docs), else
    /// walks. `opts.dir_stamps` is turned on (a warm open needs the stamps of the next
    /// save). The rules above the root are discovered as [`crate::walk`] does.
    pub fn open(
        &self,
        root: &Path,
        opts: &WalkOptions,
        source: &mut dyn ChangeSource,
    ) -> io::Result<(ProjectTree, Outcome)> {
        let mut opts = opts.clone();
        opts.dir_stamps = true;
        let repo = discover_rules(root, &opts);
        let saved = match self.load(root, &opts, repo.clone()) {
            Ok(s) => s,
            Err(r) => {
                return crate::walk::walk_with_rules(root, &opts, repo)
                    .map(|t| (t, Outcome::Cold(r)));
            }
        };
        match validate(saved, source)? {
            (Some(t), o) => Ok((t, o)),
            (None, o) => crate::walk::walk_with_rules(root, &opts, repo).map(|t| (t, o)),
        }
    }
}

/// Repository rules as [`crate::walk::walk`] discovers them.
pub fn discover_rules(root: &Path, opts: &WalkOptions) -> Option<Arc<RepoRules>> {
    opts.ignore_files.then(|| {
        Arc::new(RepoRules::discover(
            root,
            &opts.global_excludes,
            opts.case_insensitive,
            opts.dot_ignore,
        ))
    })
}

/// Validates a saved tree with `source` and refreshes what changed. `None` (with
/// [`Outcome::Cold`]) when the source reports a gap: walk instead.
pub fn validate(
    saved: Saved,
    source: &mut dyn ChangeSource,
) -> io::Result<(Option<ProjectTree>, Outcome)> {
    let Saved {
        tree,
        journal,
        mut rule_changes,
    } = saved;
    let (mut dirty, checked) = match source.changes(&tree, journal.as_ref()) {
        Changes::Dirs { dirty, checked } => (dirty, checked),
        Changes::Gap => return Ok((None, Outcome::Cold(ColdReason::Gap))),
    };
    dirty.append(&mut rule_changes);
    let n = dirty.len();
    let tree = if dirty.is_empty() {
        tree
    } else {
        tree.refresh(&dirty)?
    };
    Ok((Some(tree), Outcome::Warm { checked, dirty: n }))
}

/// Timing of [`TreeCache::open`], for reports.
pub fn timed_open(
    cache: &TreeCache,
    root: &Path,
    opts: &WalkOptions,
    source: &mut dyn ChangeSource,
) -> io::Result<(ProjectTree, Outcome, std::time::Duration)> {
    let t = Instant::now();
    let (tree, o) = cache.open(root, opts, source)?;
    Ok((tree, o, t.elapsed()))
}

fn hex(n: u8) -> char {
    char::from(if n < 10 { b'0' + n } else { b'a' + n - 10 })
}

/// The header key: everything a saved tree's validity depends on besides the disk.
fn key(root: &Path, opts: &WalkOptions, repo: Option<&RepoRules>) -> [u8; 16] {
    let mut h = Xxh3Default::new();
    let mut s = |b: &[u8]| {
        h.update(&(b.len() as u64).to_le_bytes());
        h.update(b);
    };
    s(MAGIC);
    s(&FORMAT.to_le_bytes());
    s(env!("CARGO_PKG_VERSION").as_bytes());
    s(root.as_os_str().as_encoded_bytes());
    s(&(opts.skip_dirs.len() as u64).to_le_bytes());
    for d in &opts.skip_dirs {
        s(d.as_bytes());
    }
    s(&(opts.lazy_dirs.len() as u64).to_le_bytes());
    for d in &opts.lazy_dirs {
        s(d.as_bytes());
    }
    s(opts
        .deps_dir
        .as_deref()
        .map_or(b"\0" as &[u8], str::as_bytes));
    s(opts
        .build_dir
        .as_deref()
        .map_or(b"\0" as &[u8], str::as_bytes));
    match &opts.global_excludes {
        GlobalExcludes::FromGitConfig => s(b"git"),
        GlobalExcludes::None => s(b"none"),
        GlobalExcludes::File(p) => {
            s(b"file");
            s(p.as_os_str().as_encoded_bytes());
        }
    }
    s(&[
        u8::from(opts.ignore_files),
        u8::from(opts.dot_ignore),
        opts.case_insensitive.map_or(2, u8::from),
        u8::from(opts.show_ignored),
        u8::from(opts.dir_stamps),
    ]);
    s(&(opts.max_entries as u64).to_le_bytes());
    s(&opts.max_depth.to_le_bytes());
    match repo {
        Some(r) => s(&r.fingerprint().to_le_bytes()),
        None => s(b"no rules"),
    }
    h.digest128().to_le_bytes()
}

fn push_stamp(out: &mut Vec<u8>, st: &DirStamp) {
    out.extend_from_slice(&st.mtime_ns.to_le_bytes());
    out.extend_from_slice(&st.ctime_ns.to_le_bytes());
    out.extend_from_slice(&st.ino.to_le_bytes());
    out.extend_from_slice(&u64::from(st.racy).to_le_bytes());
}

/// The file for `tree`; `None` for a truncated tree or one without stamps.
pub(crate) fn encode(tree: &ProjectTree, journal: Option<&JournalCursor>) -> Option<Vec<u8>> {
    if tree.truncated || !tree.opts.dir_stamps {
        return None;
    }
    let n = tree.len();
    let mut entries = Vec::with_capacity(n * ENTRY_REC);
    let mut stamps = Vec::new();
    let mut names = String::new();
    let mut nstamps = 0u32;
    tree.visit(|ix, e| {
        names.push_str(tree.name(ix));
        entries.extend_from_slice(&e.id.0.to_le_bytes());
        entries.extend_from_slice(&(names.len() as u32).to_le_bytes());
        entries.extend_from_slice(&e.depth.to_le_bytes());
        entries.push(u8::from(e.is_dir));
        entries.push(e.flags.0);
        if e.is_dir
            && let Some(st) = tree.dir_stamp(ix)
        {
            stamps.extend_from_slice(&ix.to_le_bytes());
            stamps.extend_from_slice(&0u32.to_le_bytes());
            push_stamp(&mut stamps, &st);
            nstamps += 1;
        }
        true
    });
    let mut p = Vec::with_capacity(
        COUNTS + JOURNAL + STAMP + entries.len() + stamps.len() + names.len() + 64,
    );
    let journal = journal.copied().unwrap_or_default();
    for v in [
        n as u32,
        tree.next_id,
        tree.loaded.len() as u32,
        tree.rules.len() as u32,
        nstamps,
        names.len() as u32,
        tree.skipped,
        journal.kind,
        u32::from(tree.root_stamp.is_some()),
        0,
    ] {
        p.extend_from_slice(&v.to_le_bytes());
    }
    p.extend_from_slice(&journal.data);
    push_stamp(&mut p, &tree.root_stamp.unwrap_or_default());
    p.extend_from_slice(&entries);
    p.extend_from_slice(&stamps);
    for id in &tree.loaded {
        p.extend_from_slice(&id.0.to_le_bytes());
    }
    for (dir, f) in &tree.rules {
        p.extend_from_slice(&dir.0.to_le_bytes());
        p.extend_from_slice(&u32::from(f.dot_ignore).to_le_bytes());
        p.extend_from_slice(&f.digest().to_le_bytes());
    }
    p.extend_from_slice(names.as_bytes());
    let key = key(tree.root(), &tree.opts, tree.repo.as_deref());
    let mut out = Vec::with_capacity(HEADER + p.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&key);
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(&(p.len() as u64).to_le_bytes());
    out.extend_from_slice(&xxh3_64(&p).to_le_bytes());
    out.extend_from_slice(&p);
    Some(out)
}

enum Reject {
    /// Written for another root, other options or rules, or another format: not an error.
    Key,
    /// Damaged or inconsistent.
    Invalid,
}

struct Rd<'a> {
    b: &'a [u8],
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Reject> {
        if self.b.len() < n {
            return Err(Reject::Invalid);
        }
        let (a, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32, Reject> {
        self.take(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap_or([0; 4])))
    }

    fn u64(&mut self) -> Result<u64, Reject> {
        self.take(8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
    }

    fn stamp(&mut self) -> Result<DirStamp, Reject> {
        let mtime_ns = self.u64()? as i64;
        let ctime_ns = self.u64()? as i64;
        let ino = self.u64()?;
        let racy = match self.u64()? {
            0 => false,
            1 => true,
            _ => return Err(Reject::Invalid),
        };
        Ok(DirStamp {
            mtime_ns,
            ctime_ns,
            ino,
            racy,
        })
    }
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= u16::MAX as usize
        && !s
            .bytes()
            .any(|b| b == b'/' || b == 0 || (cfg!(windows) && b == b'\\'))
}

fn decode(
    bytes: &[u8],
    want: &[u8; 16],
    root: &Path,
    opts: &WalkOptions,
    repo: Option<Arc<RepoRules>>,
) -> Result<Saved, Reject> {
    let mut r = Rd { b: bytes };
    let h = r.take(HEADER)?;
    if &h[..8] != MAGIC || h[8..12] != FORMAT.to_le_bytes() {
        return Err(Reject::Invalid);
    }
    if &h[16..32] != want {
        return Err(Reject::Key);
    }
    let len = u64::from_le_bytes(h[48..56].try_into().unwrap_or([0; 8]));
    let check = u64::from_le_bytes(h[56..64].try_into().unwrap_or([0; 8]));
    if h[12..16] != [0; 4] || h[32..48] != [0; 16] || len != r.b.len() as u64 {
        return Err(Reject::Invalid);
    }
    if xxh3_64(r.b) != check {
        return Err(Reject::Invalid);
    }
    let c: Vec<u32> = (0..COUNTS / 4).map(|_| r.u32()).collect::<Result<_, _>>()?;
    let [
        n,
        next_id,
        nloaded,
        nrules,
        nstamps,
        name_bytes,
        skipped,
        jkind,
        has_root,
        zero,
    ] = c[..]
    else {
        return Err(Reject::Invalid);
    };
    let (n, nloaded, nrules, nstamps) = (
        n as usize,
        nloaded as usize,
        nrules as usize,
        nstamps as usize,
    );
    if zero != 0 || has_root > 1 || n > opts.max_entries {
        return Err(Reject::Invalid);
    }
    let jdata = r.take(JOURNAL)?;
    let journal = (jkind != 0).then(|| JournalCursor {
        kind: jkind,
        data: jdata.try_into().unwrap_or([0; JOURNAL]),
    });
    let root_stamp = r.stamp()?;
    let need = n
        .checked_mul(ENTRY_REC)
        .and_then(|e| e.checked_add(nstamps.checked_mul(STAMP_REC)?))
        .and_then(|e| e.checked_add(nloaded.checked_mul(4)?))
        .and_then(|e| e.checked_add(nrules.checked_mul(RULE_REC)?))
        .and_then(|e| e.checked_add(name_bytes as usize))
        .ok_or(Reject::Invalid)?;
    if need != r.b.len() {
        return Err(Reject::Invalid);
    }
    let ents = r.take(n * ENTRY_REC)?;
    let stamp_recs = r.take(nstamps * STAMP_REC)?;
    let loaded_b = r.take(nloaded * 4)?;
    let rules_b = r.take(nrules * RULE_REC)?;
    let names = std::str::from_utf8(r.take(name_bytes as usize)?).map_err(|_| Reject::Invalid)?;

    // Entries: a pre-order tree (each depth at most one more than the previous entry's,
    // and only under a walked directory), names valid, IDs unique and below `next_id`.
    let mut fresh = Fresh::default();
    let mut rel = String::new();
    // (index, parent's rel length, id) of the open directories.
    let mut open: Vec<(u32, usize, EntryId)> = Vec::new();
    let mut ids = Vec::with_capacity(n);
    let mut name_start = 0usize;
    let mut prev: Option<(u16, bool, EntryFlags)> = None;
    for i in 0..n {
        let e = &ents[i * ENTRY_REC..(i + 1) * ENTRY_REC];
        let id = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
        let name_end = u32::from_le_bytes([e[4], e[5], e[6], e[7]]) as usize;
        let depth = u16::from_le_bytes([e[8], e[9]]);
        let is_dir = match e[10] {
            0 => false,
            1 => true,
            _ => return Err(Reject::Invalid),
        };
        let flags = EntryFlags(e[11]);
        if id == EntryId::ROOT.0 || id >= next_id || name_end < name_start {
            return Err(Reject::Invalid);
        }
        let name = names
            .get(name_start..name_end)
            .filter(|s| valid_name(s))
            .ok_or(Reject::Invalid)?;
        name_start = name_end;
        let max = match prev {
            None => 0,
            Some((d, true, f)) if !f.contains(EntryFlags::UNLOADED) => d + 1,
            Some((d, _, _)) => d,
        };
        if depth > max || (!is_dir && flags.contains(EntryFlags::UNLOADED)) {
            return Err(Reject::Invalid);
        }
        while open.len() > depth as usize {
            let (ix, rel_len, _) = open.pop().unwrap_or_else(|| unreachable!());
            fresh.node_mut(ix as usize).len = i as u32 - ix;
            rel.truncate(rel_len);
        }
        let parent = open.last().map_or(EntryId::ROOT, |o| o.2);
        fresh.push(
            Node {
                name_start: 0,
                parent,
                len: 1,
                id: EntryId(id),
                name_len: name.len() as u16,
                depth,
                is_dir,
                flags,
            },
            name,
            &rel,
        );
        if is_dir {
            open.push((i as u32, rel.len(), EntryId(id)));
            if !rel.is_empty() {
                rel.push('/');
            }
            rel.push_str(name);
        }
        ids.push(id);
        prev = Some((depth, is_dir, flags));
    }
    if name_start != names.len() {
        return Err(Reject::Invalid);
    }
    while let Some((ix, _, _)) = open.pop() {
        fresh.node_mut(ix as usize).len = n as u32 - ix;
    }
    ids.sort_unstable();
    if ids.windows(2).any(|w| w[0] == w[1]) {
        return Err(Reject::Invalid);
    }
    // Stamps: on directories, in entry order.
    let mut sr = Rd { b: stamp_recs };
    let mut last: Option<u32> = None;
    for _ in 0..nstamps {
        let ix = sr.u32()?;
        if sr.u32()? != 0 || last.is_some_and(|l| l >= ix) || ix as usize >= n {
            return Err(Reject::Invalid);
        }
        let e = &ents[ix as usize * ENTRY_REC..];
        if e[10] != 1 {
            return Err(Reject::Invalid);
        }
        let st = sr.stamp()?;
        fresh.set_stamp(ix as usize, st);
        last = Some(ix);
    }
    let mut tree = ProjectTree::default();
    tree.root = root.to_path_buf();
    tree.next_id = next_id;
    tree.opts = Arc::new(opts.clone());
    tree.skipped = skipped;
    tree.root_stamp = (has_root == 1).then_some(root_stamp);
    tree.install(None, &[Piece::Fresh(0, n as u32)], &mut fresh);
    // Loaded directories: sorted, unique, directories of this tree.
    let mut lr = Rd { b: loaded_b };
    for _ in 0..nloaded {
        let id = EntryId(lr.u32()?);
        let ok = tree.index_of(id).is_some_and(|ix| tree.entry(ix).is_dir)
            && tree.loaded.last().is_none_or(|l| *l < id);
        if !ok {
            return Err(Reject::Invalid);
        }
        tree.loaded.push(id);
    }
    // Ignore files: re-read now; a different digest refreshes the directory deeply.
    let mut rr = Rd { b: rules_b };
    let mut rule_changes = Vec::new();
    let mut last: Option<(EntryId, u32)> = None;
    for _ in 0..nrules {
        let dir = EntryId(rr.u32()?);
        let which = rr.u32()?;
        let digest = rr.u64()?;
        let ix = if dir == EntryId::ROOT {
            None
        } else {
            Some(
                tree.index_of(dir)
                    .filter(|&ix| tree.entry(ix).is_dir)
                    .ok_or(Reject::Invalid)?,
            )
        };
        if which > 1 || last.is_some_and(|l| l >= (dir, which)) || repo.is_none() {
            return Err(Reject::Invalid);
        }
        last = Some((dir, which));
        let (path, mut base) = match ix {
            None => (tree.root.clone(), String::new()),
            Some(ix) => (tree.path(ix), tree.rel_path(ix)),
        };
        if !base.is_empty() {
            base.push('/');
        }
        let prefix = repo.as_ref().map_or("", |r| r.prefix.as_str());
        base.insert_str(0, prefix);
        match IgnoreFile::read(&base, &path.join(IGNORE_NAMES[which as usize])) {
            Some(mut f) => {
                f.dot_ignore = which == 1;
                if f.digest() != digest {
                    rule_changes.push(DirtyDir {
                        dir,
                        mode: Refresh::Deep,
                    });
                }
                tree.rules.push((dir, Arc::new(f)));
            }
            None => rule_changes.push(DirtyDir {
                dir,
                mode: Refresh::Deep,
            }),
        }
    }
    tree.repo = repo;
    Ok(Saved {
        tree,
        journal,
        rule_changes,
    })
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    tmp.push(std::process::id().to_string()); // HOT-OK: once per save
    tmp.push(".");
    tmp.push(SEQ.fetch_add(1, Ordering::Relaxed).to_string()); // HOT-OK: once per save
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}
