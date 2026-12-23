//! Credo on save: debounced, coalesced, never in a test run's way (ADR 0834).
//!
//! The same shape as stale tests on save (ADR 0255), for a cheaper and more frequent job:
//!
//! - **Debounce.** A relevant save (`.ex`/`.exs` under the root, not in `deps/`, `_build/`
//!   or a hidden directory) starts a [`DEFAULT_DEBOUNCE`] window; more saves extend it.
//! - **Coalescing.** The files saved in the window, or while a run is active, are checked
//!   together by one run (one follow-up after the active one). More than
//!   [`MAX_SAVE_FILES`] at once check the project instead.
//! - **Out of the way of tests.** While a test run is queued or running, the run waits
//!   ([`Decision::Deferred`]); a test run requested while a save run is active cancels it
//!   ([`SaveScheduler::test_run_requested`]) and its files are checked again afterwards.
//!   Credo itself runs in `dev` (a different build root from `test`), so it never queues in
//!   front of a test run either way.
//! - **Trust.** Saves in an untrusted project are dropped, not replayed later (G9).
//!
//! The policy is a pure state machine with the clock passed in.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use super::{MAX_SAVE_FILES, Scope};

/// Quiet time after the last save before Credo starts. Longer than stale tests' 150 ms:
/// a Credo run costs a VM boot (≈ 0.5 s) and saves come in bursts (save all, format on
/// save); a check a third of a second after the burst still lands before the eye moves on.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(300);

/// What the scheduler wants now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to do.
    Idle,
    /// Saves are pending; poll again at `until`.
    Waiting {
        /// End of the debounce window.
        until: Instant,
    },
    /// Saves are pending, but a test run is queued or running.
    Deferred,
    /// Start a run of this scope now; it is active until [`SaveScheduler::finished`].
    Start(Scope),
}

/// See the module documentation.
#[derive(Clone, Debug)]
pub struct SaveScheduler {
    root: PathBuf,
    enabled: bool,
    debounce: Duration,
    pending: BTreeSet<PathBuf>,
    last_save: Option<Instant>,
    /// The active run's files (`None`: no run; `Some(empty)`: the project).
    active: Option<Vec<PathBuf>>,
    cancelled_for_tests: bool,
    runs: u64,
}

impl SaveScheduler {
    /// For the Mix project at `root`, enabled.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            enabled: true,
            debounce: DEFAULT_DEBOUNCE,
            pending: BTreeSet::new(),
            last_save: None,
            active: None,
            cancelled_for_tests: false,
            runs: 0,
        }
    }

    /// The project root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Turns runs on save on or off. Off drops pending saves; returns `true` when a run is
    /// active (the caller may cancel it).
    pub fn set_enabled(&mut self, on: bool) -> bool {
        self.enabled = on;
        if !on {
            self.pending.clear();
            self.last_save = None;
        }
        !on && self.active.is_some()
    }

    /// Whether runs on save are on.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Changes the debounce (tests and perf drivers).
    pub fn set_debounce(&mut self, d: Duration) {
        self.debounce = d;
    }

    /// Runs started so far.
    pub fn runs_started(&self) -> u64 {
        self.runs
    }

    /// A save run is active.
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Saves wait for a run.
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Whether a save of `path` should be checked: `.ex`/`.exs` under the root, outside
    /// `deps/`, `_build/` and hidden directories.
    pub fn is_relevant(&self, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return false;
        };
        if !matches!(rel.extension().and_then(|e| e.to_str()), Some("ex" | "exs")) {
            return false;
        }
        let mut comps = rel.components().peekable();
        while let Some(c) = comps.next() {
            let Component::Normal(name) = c else {
                return false;
            };
            if comps.peek().is_none() {
                break;
            }
            let name = name.to_string_lossy();
            if name == "deps" || name == "_build" || name.starts_with('.') {
                return false;
            }
        }
        true
    }

    /// Records a save at `now`; `trusted`: the project is trusted now (an untrusted save is
    /// dropped). Returns `true` when it counts.
    pub fn note_save(&mut self, path: &Path, trusted: bool, now: Instant) -> bool {
        if !self.enabled || !trusted || !self.is_relevant(path) {
            return false;
        }
        self.pending.insert(path.to_owned());
        self.last_save = Some(now);
        true
    }

    /// When to poll next: the end of the debounce window, if saves wait and no run is
    /// active.
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.active.is_some() || self.pending.is_empty() {
            return None;
        }
        self.last_save.map(|t| t + self.debounce)
    }

    /// The decision at `now`. `trusted`: the project is trusted now; `tests_busy`: a test
    /// run is queued or running.
    pub fn poll(&mut self, now: Instant, trusted: bool, tests_busy: bool) -> Decision {
        if !trusted {
            self.pending.clear();
            self.last_save = None;
            return Decision::Idle;
        }
        if !self.enabled || self.active.is_some() || self.pending.is_empty() {
            return Decision::Idle;
        }
        if let Some(until) = self.next_deadline()
            && now < until
        {
            return Decision::Waiting { until };
        }
        if tests_busy {
            return Decision::Deferred;
        }
        let files: Vec<PathBuf> = std::mem::take(&mut self.pending).into_iter().collect();
        self.last_save = None;
        self.runs += 1;
        let scope = if files.len() > MAX_SAVE_FILES {
            self.active = Some(Vec::new());
            Scope::Project
        } else {
            self.active = Some(files.clone());
            Scope::Files(files)
        };
        Decision::Start(scope)
    }

    /// A test run is being requested: `true` when a save run is active and should be
    /// cancelled so the test run has the machine; its files are checked again after it.
    pub fn test_run_requested(&mut self) -> bool {
        if self.active.is_some() && !self.cancelled_for_tests {
            self.cancelled_for_tests = true;
            return true;
        }
        false
    }

    /// The active run ended at `now` (any outcome). A run cancelled for a test run puts its
    /// files back (a project run: nothing to re-check file by file, so it is dropped).
    pub fn finished(&mut self, now: Instant) {
        if let Some(files) = self.active.take()
            && std::mem::take(&mut self.cancelled_for_tests)
            && self.enabled
            && !files.is_empty()
        {
            self.pending.extend(files);
            self.last_save = Some(now);
        }
    }

    /// The user started a project run: pending saves are covered by it.
    pub fn covered_by_project_run(&mut self) {
        self.pending.clear();
        self.last_save = None;
    }
}
