//! Fetch and rollback for a planned dependency edit (ticket C-13; PK-02, W12 steps 7–8,
//! G14, G15; ADRs 0312, 0313).
//!
//! One [`DepTransaction`] per "Add dependency" confirmation:
//!
//! 1. [`DepTransaction::begin`] snapshots `mix.exs` (the edited file: the project's, or the
//!    umbrella child's) and `mix.lock` — bytes and hash, or "absent" — plus the names under
//!    `deps/` and `_build/<env>/lib/`. This is W12 step 8's "before step 7".
//! 2. The planned edit is applied: [`DepTransaction::apply`] for a closed file, or the
//!    editor applies it as one undo group, saves, and reports what it wrote with
//!    [`DepTransaction::edited`].
//! 3. [`DepTransaction::fetch`] runs the Mix command ([`MixCommand`], `mix deps.get`)
//!    through the C-05 [`JobQueue`] as a user job (trusted projects only: it needs the
//!    [`TrustedProject`]). Right before Mix starts, the queue's [`StartHook`] stamps both
//!    files again, so a change made between the snapshot and the start is not taken for
//!    Mix's.
//! 4. [`FetchJob::wait`] (or [`FetchJob::finish`] with the record from the queue's
//!    [`JobEvent::Finished`](ide_mix::jobs::JobEvent::Finished)) gives the
//!    [`FetchOutcome`]: on success the resolver output, exit status, the real `mix.lock`
//!    diff and the installed dependencies; on failure or cancel a [`Rollback`].
//! 5. The [`Rollback`] *offers* to restore each file. A file is [`Restorable`] only if
//!    nothing but this operation changed it since the snapshot: `mix.exs` must still be
//!    exactly what the edit wrote, and `mix.lock` exactly what Mix left when the job ended,
//!    with Mix having started from the snapshot and not waited for another Mix process.
//!    Anything else is a [`Conflict`] with both texts for the diff, and the file is left
//!    alone; [`Rollback::restore`] re-checks at the moment it writes, so a later external
//!    edit is never overwritten. Downloaded `deps/` and `_build/` entries are listed, never
//!    removed. Nothing is written unless the user asks ([`Rollback::restore`]).
//!
//! [`Restorable`]: RollbackState::Restorable
//! [`Conflict`]: RollbackState::Conflict

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ide_mix::jobs::{
    JobHandle, JobId, JobKind, JobQueue, JobRequest, Outcome, Record, StartHook, SubmitError,
};
use ide_mix::{ProjectModel, Toolchain, TrustedProject};

use crate::lock::{LockEntry, MixLock};
use crate::planner::{Conflict, EditPlan, MixCommand};

/// Length and `ide_doc::content_hash` of a file's bytes, exactly as on disk (a BOM
/// included): the same stamp [`EditPlan::apply_to_disk`] returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stamp {
    /// Byte length.
    pub len: u64,
    /// xxh3-64 of the bytes.
    pub hash: u64,
}

impl Stamp {
    /// The stamp of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self {
            len: bytes.len() as u64,
            hash: ide_doc::content_hash(bytes),
        }
    }
}

/// `Some(bytes)`, or `None` if the file does not exist.
fn read_opt(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The stamp of `path` now (`None`: absent; an unreadable file reads as a fresh stamp that
/// matches nothing, so it is never taken for this operation's).
fn stamp_now(path: &Path) -> Option<Stamp> {
    match read_opt(path) {
        Ok(b) => b.as_deref().map(Stamp::of),
        Err(_) => Some(Stamp {
            len: u64::MAX,
            hash: 0,
        }),
    }
}

/// Which file of the operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DepFile {
    /// The edited `mix.exs`.
    MixExs,
    /// The project's `mix.lock`.
    MixLock,
}

impl DepFile {
    /// `"mix.exs"` / `"mix.lock"`.
    pub fn label(self) -> &'static str {
        match self {
            Self::MixExs => "mix.exs",
            Self::MixLock => "mix.lock",
        }
    }
}

/// A file's content at snapshot time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSnapshot {
    /// The file.
    pub path: PathBuf,
    /// Its bytes; `None` if it did not exist.
    pub bytes: Option<Vec<u8>>,
}

impl FileSnapshot {
    fn take(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            bytes: read_opt(path)?,
        })
    }

    /// Its stamp (`None`: absent).
    pub fn stamp(&self) -> Option<Stamp> {
        self.bytes.as_deref().map(Stamp::of)
    }
}

/// What W12 step 8 snapshots before the fetch.
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// The edited `mix.exs`.
    pub mix_exs: FileSnapshot,
    /// The project's `mix.lock`.
    pub mix_lock: FileSnapshot,
    deps_dir: PathBuf,
    deps_before: Vec<OsString>,
    build_dir: PathBuf,
    build_before: Vec<PathBuf>,
}

/// Names in `dir`, sorted (empty if it does not exist).
fn names(dir: &Path) -> Vec<OsString> {
    let mut v: Vec<OsString> = fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// `<env>/lib/<app>` under the build directory, sorted.
fn build_entries(build_dir: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for env in names(build_dir) {
        for app in names(&build_dir.join(&env).join("lib")) {
            v.push(build_dir.join(&env).join("lib").join(app));
        }
    }
    v.sort();
    v
}

/// The operation's state shared with the queue's start hook.
#[derive(Debug, Default)]
struct AtStart {
    /// `(mix.exs, mix.lock)` stamps right before Mix started; `None` until it starts.
    stamps: Option<(Option<Stamp>, Option<Stamp>)>,
}

/// Why [`DepTransaction::fetch`] did not start a fetch. Nothing was spawned.
#[derive(Debug)]
pub enum FetchError {
    /// The edit has not been applied ([`DepTransaction::apply`] or
    /// [`DepTransaction::edited`] first).
    NotApplied,
    /// The queue refused the job (untrusted or revoked project, no Mix).
    Submit(SubmitError),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotApplied => f.write_str("the mix.exs edit has not been applied"),
            Self::Submit(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for FetchError {}

/// One dependency add, from snapshot to outcome (module docs).
#[derive(Debug)]
pub struct DepTransaction {
    snapshot: Box<Snapshot>,
    applied: Option<Option<Stamp>>,
}

impl DepTransaction {
    /// Snapshots `mix_exs` (the file the plan edits) and the project's `mix.lock` (the
    /// probe's `lockfile`, else `<root>/mix.lock`), and lists `deps/` and `_build/*/lib/`.
    pub fn begin(model: &ProjectModel, mix_exs: &Path) -> io::Result<Self> {
        let (lockfile, deps_dir, build_dir) = match &model.probe {
            Some(p) => (
                p.lockfile.clone(),
                p.deps_path.clone(),
                p.build_path
                    .parent()
                    .map_or_else(|| model.root.join("_build"), Path::to_owned),
            ),
            None => (
                model.root.join("mix.lock"),
                model.root.join("deps"),
                model.root.join("_build"),
            ),
        };
        Ok(Self {
            snapshot: Box::new(Snapshot {
                mix_exs: FileSnapshot::take(mix_exs)?,
                mix_lock: FileSnapshot::take(&lockfile)?,
                deps_before: names(&deps_dir),
                deps_dir,
                build_before: build_entries(&build_dir),
                build_dir,
            }),
            applied: None,
        })
    }

    /// The snapshot.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Applies `plan` to the closed `mix.exs` on disk ([`EditPlan::apply_to_disk`]: refused
    /// unless the file is what the plan was made from) and remembers what it wrote.
    pub fn apply(&mut self, plan: &EditPlan) -> Result<Stamp, Conflict> {
        let (len, hash) = plan.apply_to_disk(&self.snapshot.mix_exs.path)?;
        let stamp = Stamp { len, hash };
        self.applied = Some(Some(stamp));
        Ok(stamp)
    }

    /// The editor applied the plan to the open document and saved it: `written` is the stamp
    /// of the bytes it wrote (BOM and line endings as saved).
    pub fn edited(&mut self, written: Stamp) {
        self.applied = Some(Some(written));
    }

    /// Runs `cmd` (`mix deps.get` in the Mix root) through `queue` as a user job. `env` is
    /// extra environment for the job (none in the IDE; tests point Hex at a local
    /// repository). Fails before anything runs if the edit was not applied or the queue
    /// refuses the job (G9).
    pub fn fetch(
        self,
        queue: &JobQueue,
        project: &TrustedProject,
        toolchain: &Toolchain,
        cmd: &MixCommand,
        env: Vec<(OsString, OsString)>,
    ) -> Result<FetchJob, (Self, FetchError)> {
        if self.applied.is_none() {
            return Err((self, FetchError::NotApplied));
        }
        let (kind, rest) = match cmd.args.split_first() {
            Some((t, rest)) if t == "deps.get" => (JobKind::DepsGet, rest),
            Some((t, rest)) => (JobKind::Task(t.clone()), rest),
            None => (JobKind::DepsGet, &[][..]),
        };
        let at_start = Arc::new(Mutex::new(AtStart::default()));
        let hook = {
            let at_start = at_start.clone();
            let exs = self.snapshot.mix_exs.path.clone();
            let lock = self.snapshot.mix_lock.path.clone();
            StartHook::new(move || {
                let stamps = (stamp_now(&exs), stamp_now(&lock));
                at_start.lock().unwrap_or_else(|p| p.into_inner()).stamps = Some(stamps);
            })
        };
        let mut req = JobRequest::new(kind, &cmd.cwd)
            .args(rest)
            .before_start(hook);
        req.env = env;
        match queue.submit(project, toolchain, req) {
            Ok(job) => Ok(FetchJob {
                tx: self,
                job,
                at_start,
            }),
            Err(e) => Err((self, FetchError::Submit(e))),
        }
    }
}

/// A running fetch.
#[derive(Debug)]
pub struct FetchJob {
    tx: DepTransaction,
    job: JobHandle,
    at_start: Arc<Mutex<AtStart>>,
}

impl FetchJob {
    /// The queue's job (its events, output and run-dock row).
    pub fn id(&self) -> JobId {
        self.job.id()
    }

    /// The job handle (state, output so far).
    pub fn job(&self) -> &JobHandle {
        &self.job
    }

    /// Cancels the fetch (W12 step 8: the outcome then offers rollback).
    pub fn cancel(&self) {
        self.job.cancel();
    }

    /// Blocks until the fetch ends (not on the UI thread); `Err(self)` on timeout.
    pub fn wait(self, timeout: Duration) -> Result<FetchOutcome, Self> {
        match self.job.wait(timeout) {
            Some(record) => Ok(self.finish(record)),
            None => Err(self),
        }
    }

    /// The outcome for the job's finished `record` (from
    /// [`JobEvent::Finished`](ide_mix::jobs::JobEvent::Finished)).
    pub fn finish(self, record: Record) -> FetchOutcome {
        let output = self.job.output(0).map(|o| o.bytes).unwrap_or_default();
        let snap = *self.tx.snapshot;
        let at_start = self
            .at_start
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stamps;
        let lock_now = stamp_now(&snap.mix_lock.path);
        if record.outcome.success() {
            let lock = LockChange::between(&snap.mix_lock, &snap.mix_lock.path);
            let installed = lock
                .added
                .iter()
                .chain(lock.changed.iter().map(|(_, new)| new))
                .map(|e| Installed {
                    app: e.app.clone(),
                    version: e.version().map(str::to_owned),
                    present: snap.deps_dir.join(&e.app).is_dir(),
                    dir: snap.deps_dir.join(&e.app),
                })
                .collect();
            return FetchOutcome::Resolved(Resolved {
                record,
                output,
                lock,
                installed,
            });
        }
        // What this operation itself produced (module docs, ADR 0313).
        let exs_ours = self.tx.applied.flatten();
        let started_from_snapshot = at_start.is_some_and(|(_, lock)| lock == snap.mix_lock.stamp());
        let other_mix = record.mix_lock_wait > Duration::ZERO;
        let lock_ours = (started_from_snapshot && !other_mix)
            .then_some(lock_now)
            .flatten();
        let new_deps = names(&snap.deps_dir)
            .into_iter()
            .filter(|n| snap.deps_before.binary_search(n).is_err())
            .map(|n| snap.deps_dir.join(n))
            .collect();
        let new_build = build_entries(&snap.build_dir)
            .into_iter()
            .filter(|p| snap.build_before.binary_search(p).is_err())
            .collect();
        let mut rollback = Rollback {
            files: vec![
                FileRollback::new(DepFile::MixExs, snap.mix_exs, exs_ours),
                FileRollback::new(DepFile::MixLock, snap.mix_lock, lock_ours),
            ],
            new_deps,
            new_build,
        };
        rollback.refresh();
        let failure = Failure {
            record,
            output,
            rollback,
        };
        match failure.record.outcome {
            Outcome::Cancelled { .. } => FetchOutcome::Cancelled(failure),
            _ => FetchOutcome::Failed(failure),
        }
    }
}

/// How a fetch ended.
#[derive(Debug)]
pub enum FetchOutcome {
    /// Mix exited 0 (W12 step 7). Refresh the project model and Expert; compiling is a
    /// separate, explicit action.
    Resolved(Resolved),
    /// Mix failed (resolution, network, a bad `mix.exs`), could not start, or the project's
    /// trust was revoked.
    Failed(Failure),
    /// The user cancelled.
    Cancelled(Failure),
}

impl FetchOutcome {
    /// The job's record.
    pub fn record(&self) -> &Record {
        match self {
            Self::Resolved(f) => &f.record,
            Self::Failed(f) | Self::Cancelled(f) => &f.record,
        }
    }

    /// The rollback offer (failure or cancel).
    pub fn rollback(&mut self) -> Option<&mut Rollback> {
        match self {
            Self::Resolved(_) => None,
            Self::Failed(f) | Self::Cancelled(f) => Some(&mut f.rollback),
        }
    }
}

/// A successful fetch.
#[derive(Debug)]
pub struct Resolved {
    /// The job record (argv, exit status, duration, toolchain).
    pub record: Record,
    /// Mix's output (resolver lines, "* Getting …").
    pub output: Vec<u8>,
    /// The real `mix.lock` change.
    pub lock: LockChange,
    /// Added or changed lock entries and where their source now is (`deps/<app>`).
    pub installed: Vec<Installed>,
}

/// A locked dependency after the fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The app.
    pub app: String,
    /// Locked version (Hex).
    pub version: Option<String>,
    /// `deps/<app>`.
    pub dir: PathBuf,
    /// The directory exists (the source is navigable).
    pub present: bool,
}

/// A failed or cancelled fetch.
#[derive(Debug)]
pub struct Failure {
    /// The job record (outcome, exit status).
    pub record: Record,
    /// Mix's output (the resolver's explanation).
    pub output: Vec<u8>,
    /// What can be restored.
    pub rollback: Rollback,
}

/// The `mix.lock` before and after, and the entry-level diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockChange {
    /// Text before (`None`: there was no lock).
    pub before: Option<String>,
    /// Text after.
    pub after: Option<String>,
    /// New entries.
    pub added: Vec<LockEntry>,
    /// Entries gone.
    pub removed: Vec<LockEntry>,
    /// Entries whose source changed: (before, after).
    pub changed: Vec<(LockEntry, LockEntry)>,
}

impl LockChange {
    fn between(before: &FileSnapshot, path: &Path) -> Self {
        let text = |b: Option<Vec<u8>>| b.map(|b| String::from_utf8_lossy(&b).into_owned());
        let before = text(before.bytes.clone());
        let after = text(read_opt(path).ok().flatten());
        Self::diff(before, after)
    }

    /// The diff of two lock texts.
    pub fn diff(before: Option<String>, after: Option<String>) -> Self {
        let parse = |t: &Option<String>| t.as_deref().map(MixLock::parse).unwrap_or_default();
        let (a, b) = (parse(&before), parse(&after));
        let mut out = Self {
            before,
            after,
            added: Vec::new(),
            removed: Vec::new(),
            changed: Vec::new(),
        };
        for e in &b.entries {
            match a.get(&e.app) {
                None => out.added.push(e.clone()),
                Some(old) if old != e => out.changed.push((old.clone(), e.clone())),
                Some(_) => {}
            }
        }
        out.removed = a
            .entries
            .iter()
            .filter(|e| b.get(&e.app).is_none())
            .cloned()
            .collect();
        out
    }

    /// True if the lock did not change.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// What the rollback offer says about one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RollbackState {
    /// Only this operation changed it: restoring writes the snapshot back (or removes the
    /// file if it did not exist).
    Restorable,
    /// It is as it was at the snapshot: nothing to restore.
    Unchanged,
    /// Something other than this operation changed it since the snapshot (another editor,
    /// a terminal `mix`, `git`): show the diff, leave the file alone.
    Conflict {
        /// The snapshot's bytes (`None`: the file did not exist).
        snapshot: Option<Vec<u8>>,
        /// The bytes now (`None`: the file is gone).
        current: Option<Vec<u8>>,
    },
    /// Restored by [`Rollback::restore`].
    Restored,
}

/// One file of the rollback offer.
#[derive(Clone, Debug)]
pub struct FileRollback {
    /// Which file.
    pub file: DepFile,
    /// Its path.
    pub path: PathBuf,
    /// The offer.
    pub state: RollbackState,
    snapshot: FileSnapshot,
    /// The content this operation left (`None`: none attributable to it).
    ours: Option<Stamp>,
}

impl FileRollback {
    fn new(file: DepFile, snapshot: FileSnapshot, ours: Option<Stamp>) -> Self {
        Self {
            file,
            path: snapshot.path.clone(),
            state: RollbackState::Unchanged,
            snapshot,
            ours,
        }
    }

    fn classify(&self) -> io::Result<(RollbackState, Option<Vec<u8>>)> {
        let current = read_opt(&self.path)?;
        let now = current.as_deref().map(Stamp::of);
        let state = if now == self.snapshot.stamp() {
            RollbackState::Unchanged
        } else if now.is_some() && now == self.ours {
            RollbackState::Restorable
        } else {
            RollbackState::Conflict {
                snapshot: self.snapshot.bytes.clone(),
                current: current.clone(),
            }
        };
        Ok((state, current))
    }
}

/// Why [`Rollback::restore`] did not write.
#[derive(Debug)]
pub enum RestoreError {
    /// The file changed since the offer was made; its new state (shown instead).
    NotRestorable(RollbackState),
    /// Reading or writing failed.
    Io(io::Error),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRestorable(RollbackState::Conflict { .. }) => {
                f.write_str("the file was changed by something else; it was left alone")
            }
            Self::NotRestorable(_) => f.write_str("nothing to restore"),
            Self::Io(e) => write!(f, "could not restore the file: {e}"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// The rollback offer after a failed or cancelled fetch (W12 step 8).
#[derive(Clone, Debug)]
pub struct Rollback {
    files: Vec<FileRollback>,
    /// `deps/<name>` entries that appeared during the operation (listed, not removed).
    pub new_deps: Vec<PathBuf>,
    /// `_build/<env>/lib/<app>` entries that appeared (listed, not removed).
    pub new_build: Vec<PathBuf>,
}

impl Rollback {
    /// `mix.exs` then `mix.lock`.
    pub fn files(&self) -> &[FileRollback] {
        &self.files
    }

    /// The offer for `file`.
    pub fn state(&self, file: DepFile) -> &RollbackState {
        &self.files[file as usize].state
    }

    /// Re-reads both files and updates the offer (call when the watcher reports a change
    /// to either while the offer is shown). A restored file stays restored unless it
    /// changed again.
    pub fn refresh(&mut self) {
        for f in &mut self.files {
            if f.state == RollbackState::Restored && stamp_now(&f.path) == f.snapshot.stamp() {
                continue;
            }
            f.state = match f.classify() {
                Ok((s, _)) => s,
                Err(_) => RollbackState::Conflict {
                    snapshot: f.snapshot.bytes.clone(),
                    current: None,
                },
            };
        }
    }

    /// Restores `file` to its snapshot if, right now, it is still exactly what this
    /// operation left ([`RollbackState::Restorable`]); otherwise writes nothing and
    /// returns its current state. Writes atomically (temporary file and rename), or
    /// removes the file if it did not exist at the snapshot.
    pub fn restore(&mut self, file: DepFile) -> Result<(), RestoreError> {
        let f = &mut self.files[file as usize];
        let (state, _) = f.classify().map_err(RestoreError::Io)?;
        if state != RollbackState::Restorable {
            f.state = state.clone();
            return Err(RestoreError::NotRestorable(state));
        }
        match &f.snapshot.bytes {
            Some(b) => crate::planner::write_atomic(&f.path, b).map_err(RestoreError::Io)?,
            None => fs::remove_file(&f.path).map_err(RestoreError::Io)?,
        }
        f.state = RollbackState::Restored;
        Ok(())
    }

    /// Restores every restorable file; the errors of those that were not.
    pub fn restore_all(&mut self) -> Vec<(DepFile, RestoreError)> {
        let mut errs = Vec::new();
        for file in [DepFile::MixExs, DepFile::MixLock] {
            if self.state(file) == &RollbackState::Restorable
                && let Err(e) = self.restore(file)
            {
                errs.push((file, e));
            }
        }
        errs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("iridis-fetch-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    fn offer(path: &Path, before: Option<&[u8]>, ours: Option<&[u8]>) -> Rollback {
        let snap = FileSnapshot {
            path: path.to_owned(),
            bytes: before.map(<[u8]>::to_vec),
        };
        let other = FileSnapshot {
            path: path.with_extension("other"),
            bytes: None,
        };
        let mut rb = Rollback {
            files: vec![
                FileRollback::new(DepFile::MixExs, snap, ours.map(Stamp::of)),
                FileRollback::new(DepFile::MixLock, other, None),
            ],
            new_deps: Vec::new(),
            new_build: Vec::new(),
        };
        rb.refresh();
        rb
    }

    #[test]
    fn only_this_operations_change_is_restorable() {
        let t = tmp("classify");
        let p = t.0.join("mix.exs");
        fs::write(&p, b"edited").unwrap();
        let mut rb = offer(&p, Some(b"original"), Some(b"edited"));
        assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restorable);
        // The absent lock stayed absent.
        assert_eq!(rb.state(DepFile::MixLock), &RollbackState::Unchanged);
        rb.restore(DepFile::MixExs).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"original");
        assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restored);
        rb.refresh();
        assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restored);
        // Nothing to restore any more.
        assert!(matches!(
            rb.restore(DepFile::MixExs),
            Err(RestoreError::NotRestorable(RollbackState::Unchanged))
        ));
    }

    #[test]
    fn a_change_by_anything_else_is_a_conflict_and_left_alone() {
        let t = tmp("conflict");
        let p = t.0.join("mix.exs");
        fs::write(&p, b"theirs").unwrap();
        let mut rb = offer(&p, Some(b"original"), Some(b"edited"));
        let RollbackState::Conflict { snapshot, current } = rb.state(DepFile::MixExs).clone()
        else {
            panic!("{:?}", rb.state(DepFile::MixExs));
        };
        assert_eq!(snapshot.as_deref(), Some(&b"original"[..]));
        assert_eq!(current.as_deref(), Some(&b"theirs"[..]));
        assert!(rb.restore(DepFile::MixExs).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"theirs");
        // Restorable when offered, changed before the click: refused at the click.
        fs::write(&p, b"edited").unwrap();
        rb.refresh();
        assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restorable);
        fs::write(&p, b"newer").unwrap();
        assert!(matches!(
            rb.restore(DepFile::MixExs),
            Err(RestoreError::NotRestorable(RollbackState::Conflict { .. }))
        ));
        assert_eq!(fs::read(&p).unwrap(), b"newer");
        // Nothing attributable to the operation: any change is a conflict.
        fs::write(&p, b"edited").unwrap();
        let rb = offer(&p, Some(b"original"), None);
        assert!(matches!(
            rb.state(DepFile::MixExs),
            RollbackState::Conflict { .. }
        ));
        // Deleted by someone else.
        fs::remove_file(&p).unwrap();
        let rb = offer(&p, Some(b"original"), Some(b"edited"));
        assert!(matches!(
            rb.state(DepFile::MixExs),
            RollbackState::Conflict { current: None, .. }
        ));
    }

    #[test]
    fn a_file_that_did_not_exist_is_removed_on_restore() {
        let t = tmp("absent");
        let p = t.0.join("mix.lock");
        fs::write(&p, b"%{}").unwrap();
        let mut rb = offer(&p, None, Some(b"%{}"));
        assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restorable);
        rb.restore(DepFile::MixExs).unwrap();
        assert!(!p.exists());
    }

    #[test]
    fn lock_diff_by_entry() {
        let a = r#"%{
  "jason": {:hex, :jason, "1.4.4", "aa", [:mix], [], "hexpm", "bb"},
  "plug": {:hex, :plug, "1.16.0", "cc", [:mix], [], "hexpm", "dd"},
}
"#;
        let b = r#"%{
  "jason": {:hex, :jason, "1.4.5", "ee", [:mix], [], "hexpm", "ff"},
  "mint": {:hex, :mint, "1.7.1", "11", [:mix], [], "hexpm", "22"},
}
"#;
        let d = LockChange::diff(Some(a.into()), Some(b.into()));
        assert_eq!(d.added.len(), 1);
        assert_eq!(d.added[0].app, "mint");
        assert_eq!(d.removed[0].app, "plug");
        assert_eq!(d.changed[0].0.version(), Some("1.4.4"));
        assert_eq!(d.changed[0].1.version(), Some("1.4.5"));
        assert!(LockChange::diff(None, None).is_empty());
        let fresh = LockChange::diff(None, Some(b.into()));
        assert_eq!(fresh.added.len(), 2);
    }
}
