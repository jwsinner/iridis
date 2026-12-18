//! Job records (spec §8.4) and the audit log of every spawn attempt.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Identifies one run (one spawn attempt) within a [`crate::Supervisor`].
///
/// Invariant: unique and strictly increasing per supervisor, starting at 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(pub NonZeroU64);

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "run-{}", self.0)
    }
}

/// How the root process of an owned tree ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitInfo {
    /// Exited with this code (on Windows, the process exit code, which may be the value
    /// passed to `TerminateProcess`/`TerminateJobObject`).
    Code(i32),
    /// Killed by this Unix signal.
    Signal(i32),
}

/// What ended an owned tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminatedBy {
    /// The tree ended on its own, without the IDE asking.
    Exited,
    /// The tree ended within the grace period after a graceful stop request
    /// (SIGTERM/SIGHUP on Unix; CTRL_BREAK, WM_CLOSE or pseudoconsole close on Windows).
    Graceful,
    /// The tree had to be killed (SIGKILL on Unix, process/job termination on Windows),
    /// including when an owned handle was dropped without being stopped.
    Forced,
}

/// Lifecycle state of a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    /// The spawn failed; nothing is running.
    FailedToSpawn(std::io::ErrorKind),
    /// The root process is running (or has not been reaped yet).
    Running,
    /// The job is over.
    Finished {
        /// When the end was observed.
        stopped: SystemTime,
        /// Root process exit, if it could be collected.
        exit: Option<ExitInfo>,
        /// What ended the tree.
        terminated_by: TerminatedBy,
    },
}

/// The record of one spawn attempt (spec §8.4).
///
/// Invariant: holds environment variable *names* only; values are never stored, so a
/// record can be logged or shown without leaking secrets (spec §9.2).
#[derive(Clone, Debug)]
pub struct JobRecord {
    /// Run identifier.
    pub run_id: RunId,
    /// Program followed by its arguments, exactly as requested.
    pub argv: Vec<OsString>,
    /// Working directory, if one was set (otherwise the IDE's).
    pub cwd: Option<PathBuf>,
    /// Names of variables set or removed, sorted.
    pub env_names: Vec<OsString>,
    /// True if the environment was cleared before applying changes.
    pub env_cleared: bool,
    /// True for PTY spawns.
    pub pty: bool,
    /// OS process ID of the root, once spawned.
    pub pid: Option<u32>,
    /// When the spawn was attempted.
    pub started: SystemTime,
    /// Current state.
    pub state: JobState,
}

/// Bounded, shared log of job records; one per supervisor.
///
/// Invariants: records are kept in `run_id` order; at most `capacity` are retained (oldest
/// evicted first), while [`AuditLog::total`] counts every attempt ever made, so "nothing was
/// spawned" can be proven even after eviction.
#[derive(Debug)]
pub(crate) struct AuditLog {
    // HOT-OK: touched once per spawn and once per exit, never per byte of output or per
    // keystroke; a lock-free ring would add complexity for no measurable gain.
    #[allow(clippy::disallowed_types)]
    records: std::sync::Mutex<VecDeque<JobRecord>>,
    capacity: usize,
    next_id: AtomicU64,
}

impl AuditLog {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            #[allow(clippy::disallowed_types)] // HOT-OK: see field comment.
            records: std::sync::Mutex::new(VecDeque::with_capacity(capacity.min(1024))),
            capacity: capacity.max(1),
            next_id: AtomicU64::new(1),
        }
    }

    pub(crate) fn next_run_id(&self) -> RunId {
        let n = self.next_id.fetch_add(1, Ordering::Relaxed);
        RunId(NonZeroU64::new(n).unwrap_or(NonZeroU64::MIN))
    }

    pub(crate) fn total(&self) -> u64 {
        self.next_id.load(Ordering::Relaxed) - 1
    }

    pub(crate) fn push(&self, record: JobRecord) {
        let mut g = self.records.lock().unwrap_or_else(|p| p.into_inner());
        if g.len() == self.capacity {
            g.pop_front();
        }
        // Run IDs are allocated before the spawn, so concurrent spawns may push out of
        // order; insert in place to keep the deque sorted for binary search.
        let at = g.partition_point(|r| r.run_id < record.run_id);
        g.insert(at, record);
    }

    pub(crate) fn update(&self, run_id: RunId, f: impl FnOnce(&mut JobRecord)) {
        let mut g = self.records.lock().unwrap_or_else(|p| p.into_inner());
        if let Ok(i) = g.binary_search_by_key(&run_id, |r| r.run_id) {
            f(&mut g[i]);
        }
    }

    pub(crate) fn snapshot(&self) -> AuditSnapshot {
        let g = self.records.lock().unwrap_or_else(|p| p.into_inner());
        AuditSnapshot {
            records: g.iter().cloned().collect(),
            total: self.total(),
        }
    }
}

/// A point-in-time copy of the audit log.
#[derive(Clone, Debug)]
pub struct AuditSnapshot {
    records: Vec<JobRecord>,
    total: u64,
}

impl AuditSnapshot {
    /// Spawn attempts ever made by the supervisor (including evicted records).
    pub fn total_spawn_attempts(&self) -> u64 {
        self.total
    }

    /// Retained records, oldest first.
    pub fn records(&self) -> &[JobRecord] {
        &self.records
    }

    /// Iterates retained records, oldest first.
    pub fn iter(&self) -> std::slice::Iter<'_, JobRecord> {
        self.records.iter()
    }
}

impl IntoIterator for AuditSnapshot {
    type Item = JobRecord;
    type IntoIter = std::vec::IntoIter<JobRecord>;
    fn into_iter(self) -> Self::IntoIter {
        self.records.into_iter()
    }
}

impl<'a> IntoIterator for &'a AuditSnapshot {
    type Item = &'a JobRecord;
    type IntoIter = std::slice::Iter<'a, JobRecord>;
    fn into_iter(self) -> Self::IntoIter {
        self.records.iter()
    }
}
