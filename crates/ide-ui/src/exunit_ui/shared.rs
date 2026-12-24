//! The test state shared between the UI thread and the run drivers (ADR 0270).
//!
//! One [`Shared`] per open project, behind a mutex: the [`Catalog`] (tree, results, live
//! states), the [`Discoverer`] used for re-discovery, and the runs the run dock lists.
//! Drivers fold a burst of events per lock (all that is ready, at most [`BURST`]); the UI
//! thread locks it to read the rows it draws (visible rows only) and to issue commands.
//! Neither side holds it across a blocking call. `generation` changes with every write, so
//! a view that saw the same generation has nothing to redraw.
//!
//! Locks are taken on the UI thread for at most the visible rows' reads (tens of µs) or one
//! file's re-discovery; drivers hold it for one burst (≈ 1.4 µs per event, BURST events at
//! most). The alternative of a snapshot per frame copies the 5,000-node tree each frame.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use gpui_kit::SharedString;
use ide_exunit::{
    Catalog, Discoverer, FailureView, JobCanceller, Outcome, RunReason, RunSeq, TestJob,
};
use ide_mix::jobs::{JobId, MixLock};

/// Events one driver folds per lock at most (then it releases the lock and wakes the UI).
pub const BURST: usize = 1024;

/// Bytes of console output kept per run for the dock (the end is kept).
pub const OUTPUT_CAP: usize = 256 * 1024;

/// Finished runs whose job (model and console) is kept for failure views.
pub const KEEP_JOBS: usize = 8;

/// Runs the dock lists (oldest finished ones are dropped first).
pub const KEEP_RUNS: usize = 24;

/// The shared state. See the module docs.
pub struct Shared {
    /// The test tree and results of the open project.
    pub catalog: Catalog,
    /// Re-discovery state (one scanner, reused).
    pub discoverer: Discoverer,
    /// Runs, oldest first.
    pub runs: Vec<RunEntry>,
    /// Bumped on every change.
    pub generation: u64,
    /// The earliest event folded since the UI last drew (event → rendered latency).
    pub undrawn_since: Option<Instant>,
    /// A run that ended and whose result was not yet drawn (`s2f.test`).
    pub ended_undrawn: Option<(RunSeq, RunReason)>,
    /// Test-file texts waiting to be re-discovered (newest per file). A background task
    /// takes them; a command built before it ran takes them first, so a run started right
    /// after a save or an edit uses the lines as they are now (JB-29, ADR 1141).
    pub pending: Vec<(std::path::PathBuf, String)>,
}

/// The shared state's handle.
pub type SharedRef = Arc<Mutex<Shared>>;

/// Locks `s`, recovering from a poisoned lock (a panicking driver must not take the
/// tests view down with it).
pub fn lock(s: &SharedRef) -> MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shared {
    /// State for `catalog`.
    pub fn new(catalog: Catalog) -> Self {
        Self {
            catalog,
            discoverer: Discoverer::new(),
            runs: Vec::new(),
            generation: 0,
            undrawn_since: None,
            ended_undrawn: None,
            pending: Vec::new(),
        }
    }

    /// Re-discovers the pending test-file texts; bumps the generation if the tree changed.
    pub fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let before = self.catalog.structure_version();
        for (path, text) in std::mem::take(&mut self.pending) {
            self.catalog
                .discover_file(&mut self.discoverer, &path, text.as_bytes());
        }
        if self.catalog.structure_version() != before {
            self.generation += 1;
        }
    }

    /// The run with queue job `id`.
    pub fn run_mut(&mut self, id: JobId) -> Option<&mut RunEntry> {
        self.runs.iter_mut().find(|r| r.id == id)
    }

    /// The run with queue job `id`.
    pub fn run(&self, id: JobId) -> Option<&RunEntry> {
        self.runs.iter().find(|r| r.id == id)
    }

    /// The run that produced catalog run `seq`.
    pub fn run_of_seq(&self, seq: RunSeq) -> Option<&RunEntry> {
        self.runs.iter().find(|r| r.seq == seq)
    }

    /// Whether a user run is queued or running (stale runs defer to it).
    pub fn user_busy(&self) -> bool {
        self.runs
            .iter()
            .any(|r| r.reason == RunReason::User && !r.phase.is_over())
    }

    /// Adds a run, dropping the oldest finished ones beyond [`KEEP_RUNS`] and the jobs of
    /// finished ones beyond [`KEEP_JOBS`].
    pub fn push_run(&mut self, entry: RunEntry) {
        self.runs.push(entry);
        while self.runs.len() > KEEP_RUNS {
            match self.runs.iter().position(|r| r.phase.is_over()) {
                Some(i) => {
                    self.runs.remove(i);
                }
                None => break,
            }
        }
        self.trim_jobs();
        self.generation += 1;
    }

    /// Keeps the job of the newest [`KEEP_JOBS`] finished runs.
    pub fn trim_jobs(&mut self) {
        let mut kept = 0;
        for r in self.runs.iter_mut().rev() {
            if r.job.is_some() {
                kept += 1;
                if kept > KEEP_JOBS {
                    r.job = None;
                }
            }
        }
    }

    /// Notes that something changed at `now` that the UI has not drawn yet.
    pub fn touched(&mut self, now: Instant) {
        self.generation += 1;
        self.undrawn_since.get_or_insert(now);
    }
}

/// Where a run is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunPhase {
    /// Waiting for an earlier IDE job on the build root.
    Queued {
        /// 1 for next.
        position: usize,
    },
    /// `mix test` is running.
    Running,
    /// Running, but Mix waits for a lock another OS process holds.
    WaitingForMix {
        /// Which lock.
        lock: MixLock,
        /// The holder's PID.
        held_by: Option<u32>,
    },
    /// The run could not start.
    StartFailed(String),
    /// Over.
    Finished(Outcome),
}

impl RunPhase {
    /// Whether the run is over.
    pub fn is_over(&self) -> bool {
        matches!(self, RunPhase::StartFailed(_) | RunPhase::Finished(_))
    }

    /// The state as the dock and the status bar show it.
    pub fn label(&self) -> SharedString {
        match self {
            RunPhase::Queued { position: 1 } => "Queued (next)".into(),
            RunPhase::Queued { position } => format!("Queued ({position} ahead)").into(),
            RunPhase::Running => "Running".into(),
            RunPhase::WaitingForMix { held_by, lock } => {
                let what = match lock {
                    MixLock::Build => "the build directory",
                    MixLock::Deps => "the deps directory",
                };
                match held_by {
                    Some(pid) => format!("Waiting for Mix ({what} held by process {pid})").into(),
                    None => format!("Waiting for Mix ({what})").into(),
                }
            }
            RunPhase::StartFailed(why) => format!("Could not start: {why}").into(),
            RunPhase::Finished(o) => outcome_label(*o).into(),
        }
    }
}

/// An outcome in words. A cancelled run is never called a pass (TE-02).
pub fn outcome_label(o: Outcome) -> &'static str {
    match o {
        Outcome::Passed => "Passed",
        Outcome::Failed => "Failed",
        Outcome::Cancelled => "Cancelled (not a pass)",
        Outcome::StartupFailed => "Did not start (compile or test_helper error)",
        Outcome::Interrupted => "Interrupted (the test VM stopped)",
        Outcome::NoEvents => "No results (the formatter did not report)",
        Outcome::NothingRan => "No tests ran (the selection matched none)",
        Outcome::Incomplete => "Results incomplete (see the console; not a pass)",
    }
}

/// Counts of finished tests in a run, kept as events arrive (no pass over the model).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveCounts {
    /// Passed.
    pub passed: u32,
    /// Failed or invalid.
    pub failed: u32,
    /// Skipped (`@tag :skip`, or a state this build does not know).
    pub skipped: u32,
    /// Excluded by the run's filter (the tests a line or `--only` run did not select).
    pub excluded: u32,
    /// Tests the run announced (module starts).
    pub announced: u32,
}

impl LiveCounts {
    /// Finished so far.
    pub fn done(&self) -> u32 {
        self.passed + self.failed + self.skipped + self.excluded
    }
}

/// A request a running driver serves between events (the cockpit of a test of a run
/// that is still going).
pub type ViewRequest = Box<dyn FnOnce(&TestJob) + Send>;

/// One test run as the dock lists it.
pub struct RunEntry {
    /// The queue's job.
    pub id: JobId,
    /// The catalog's run.
    pub seq: RunSeq,
    /// User or stale.
    pub reason: RunReason,
    /// What the user asked for ("Run file", "Rerun failed").
    pub title: SharedString,
    /// `mix test …` exactly as run, from `cwd`.
    pub command: SharedString,
    /// The directory it runs in.
    pub cwd: PathBuf,
    /// Set when the command selects more than the target.
    pub note: Option<SharedString>,
    /// Where it is.
    pub phase: RunPhase,
    /// Results so far.
    pub counts: LiveCounts,
    /// Console output, the end kept.
    pub output: OutputTail,
    /// Seeds of its suites, as they start.
    pub seed: Option<u64>,
    /// When it was requested.
    pub requested: Instant,
    /// When `mix test` started.
    pub started: Option<Instant>,
    /// When it ended.
    pub ended: Option<Instant>,
    /// Cancels it (queued: withdrawn; running: stopped).
    pub cancel: JobCanceller,
    /// Requests for the driver while it runs.
    pub requests: Option<Sender<ViewRequest>>,
    /// The finished job (model and console), for failure views.
    pub job: Option<TestJob>,
    /// Events the run lost.
    pub lost: u64,
}

impl RunEntry {
    /// Elapsed time since it started (or was requested), to its end.
    pub fn elapsed(&self, now: Instant) -> Duration {
        let from = self.started.unwrap_or(self.requested);
        self.ended.unwrap_or(now).saturating_duration_since(from)
    }
}

/// The end of a byte stream, bounded, with the count of bytes dropped before it.
#[derive(Clone, Debug, Default)]
pub struct OutputTail {
    bytes: Vec<u8>,
    dropped: u64,
    version: u64,
}

impl OutputTail {
    /// Appends `b`, dropping the oldest bytes beyond [`OUTPUT_CAP`] (in halves, so the
    /// cost stays linear).
    pub fn push(&mut self, b: &[u8]) {
        self.version += 1;
        self.bytes.extend_from_slice(b);
        if self.bytes.len() > OUTPUT_CAP {
            let cut = self.bytes.len() - OUTPUT_CAP / 2;
            self.bytes.drain(..cut);
            self.dropped += cut as u64;
        }
    }

    /// The bytes kept.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Bytes dropped before [`bytes`](Self::bytes).
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Changes with every push.
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// A failure view as the UI receives it.
pub type View = Arc<FailureView>;

/// Streaming cost samples of the current run (UI thread only): event folded → frame
/// presented, and the navigator's per-frame recompute. Logged when a run ends.
#[derive(Default)]
pub struct UiStats {
    latency_us: Vec<u32>,
    recompute_us: Vec<u32>,
}

thread_local! {
    static STATS: std::cell::RefCell<UiStats> = std::cell::RefCell::new(UiStats::default());
}

const MAX_SAMPLES: usize = 1 << 16;

/// Records one event → frame latency.
pub fn record_latency(d: Duration) {
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        if s.latency_us.len() < MAX_SAMPLES {
            s.latency_us
                .push(d.as_micros().min(u32::MAX as u128) as u32);
        }
    });
}

/// Records one navigator recompute.
pub fn record_recompute(d: Duration) {
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        if s.recompute_us.len() < MAX_SAMPLES {
            s.recompute_us
                .push(d.as_micros().min(u32::MAX as u128) as u32);
        }
    });
}

/// The samples since the last call, summarized (`None` when there were none).
pub fn take_stats() -> Option<String> {
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        if s.latency_us.is_empty() && s.recompute_us.is_empty() {
            return None;
        }
        let q = |v: &mut Vec<u32>| -> String {
            if v.is_empty() {
                return "none".to_owned();
            }
            v.sort_unstable();
            let at = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize] as f64 / 1000.0;
            format!(
                "n={} p50={:.2} ms p95={:.2} ms max={:.2} ms",
                v.len(),
                at(0.5),
                at(0.95),
                at(1.0)
            )
        };
        let out = format!(
            "event→frame {}; navigator recompute {}",
            q(&mut s.latency_us),
            q(&mut s.recompute_us)
        );
        s.latency_us.clear();
        s.recompute_us.clear();
        Some(out)
    })
}

#[cfg(test)]
mod tests {
    use super::{OUTPUT_CAP, OutputTail};

    #[test]
    fn output_keeps_the_end_and_counts_what_it_dropped() {
        let mut o = OutputTail::default();
        let chunk = vec![b'x'; 4096];
        for _ in 0..200 {
            o.push(&chunk);
        }
        assert!(o.bytes().len() <= OUTPUT_CAP);
        assert_eq!(o.bytes().len() as u64 + o.dropped(), 200 * 4096);
        assert_eq!(o.version(), 200);
    }
}
