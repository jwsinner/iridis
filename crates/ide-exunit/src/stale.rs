//! Stale tests on save (ticket D-04, T6 / ADR 0004, TE-02, §9.2; ADR 0255).
//!
//! Opt-in and off by default. A save of a `.ex`/`.exs` file under the project (outside
//! `deps/`, `_build/` and hidden directories) starts a short debounce window; when it ends,
//! one `mix test --stale` runs from the project (umbrella) root through the C-05 queue
//! ([`TestJob`]). Rules:
//!
//! - **Coalescing.** Saves in the window, or during a stale run, produce one run (one
//!   follow-up after the active run).
//! - **Never in the user's way.** While a user test run is queued or running, the stale run
//!   waits; a user run requested while a stale run is active cancels the stale run, so the
//!   user's run is not queued behind it. The cancelled stale set runs again afterwards.
//! - **Trust.** Nothing runs without a live [`TrustedProject`]; saves in an untrusted
//!   project are dropped (no run is remembered for later).
//!
//! [`StaleScheduler`] is the policy, a pure state machine with the clock passed in (tests use
//! a fake clock). [`StaleRunner`] drives it with a real [`TestJob`].

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use ide_mix::jobs::{JobQueue, SubmitError};
use ide_mix::{Toolchain, TrustedProject};

use crate::job::{JobOptions, TestJob, TestJobEvent};
use crate::model::{Outcome, RunRequest};
use crate::runner::{ExUnitRunner, RunOptions};

/// Default debounce after the last save (ADR 0255).
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(150);

/// The user's stale-run setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaleSettings {
    /// Run stale tests on save. Off by default (T6: opt-in).
    pub enabled: bool,
    /// Quiet time after the last save before the run starts.
    pub debounce: Duration,
}

impl Default for StaleSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            debounce: DEFAULT_DEBOUNCE,
        }
    }
}

/// What the scheduler wants now ([`StaleScheduler::poll`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StaleDecision {
    /// Nothing to do (disabled, nothing saved, or a stale run is active).
    Idle,
    /// Saves are pending; poll again at `until`.
    Waiting {
        /// End of the debounce window.
        until: Instant,
    },
    /// Saves are pending but a user test run is queued or running.
    Deferred,
    /// Start this run now (`mix test --stale` in the project root). The scheduler now
    /// counts a stale run as active until [`StaleScheduler::finished`].
    Start(RunRequest),
}

/// The stale-run policy. See the module documentation.
#[derive(Clone, Debug)]
pub struct StaleScheduler {
    root: PathBuf,
    settings: StaleSettings,
    /// Time of the last relevant save not yet covered by a started run.
    pending: Option<Instant>,
    active: bool,
    /// The active run is being cancelled for a user run: re-arm when it ends.
    cancelled_for_user: bool,
    runs: u64,
}

impl StaleScheduler {
    /// A scheduler for the Mix project (or umbrella) at `root`.
    pub fn new(root: impl Into<PathBuf>, settings: StaleSettings) -> Self {
        Self {
            root: root.into(),
            settings,
            pending: None,
            active: false,
            cancelled_for_user: false,
            runs: 0,
        }
    }

    /// The project root runs start in.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The current settings.
    pub fn settings(&self) -> StaleSettings {
        self.settings
    }

    /// Changes the settings. Disabling drops pending saves; returns `true` when a stale run
    /// is active and should be cancelled (the user turned the feature off).
    pub fn set_settings(&mut self, settings: StaleSettings) -> bool {
        self.settings = settings;
        if !settings.enabled {
            self.pending = None;
            return self.active;
        }
        false
    }

    /// Whether a stale run is active (started, not finished).
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether saves wait for a run.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Stale runs started so far.
    pub fn runs_started(&self) -> u64 {
        self.runs
    }

    /// Whether a save of `path` should trigger a stale run: an `.ex`/`.exs` file under the
    /// root, not under `deps/`, `_build/` or a hidden directory.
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
                break; // the file name itself
            }
            let name = name.to_string_lossy();
            if name == "deps" || name == "_build" || name.starts_with('.') {
                return false;
            }
        }
        true
    }

    /// Records a save at `now`. Returns `true` when the save counts (enabled and relevant).
    pub fn note_save(&mut self, path: &Path, now: Instant) -> bool {
        if !self.settings.enabled || !self.is_relevant(path) {
            return false;
        }
        self.pending = Some(now);
        true
    }

    /// When the scheduler next wants a [`poll`](Self::poll) (the end of the debounce window),
    /// if saves are pending and no stale run is active.
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.active || !self.settings.enabled {
            return None;
        }
        self.pending.map(|t| t + self.settings.debounce)
    }

    /// Decides at `now`. `trusted`: a live [`TrustedProject`] exists for the root.
    /// `user_busy`: a user test run is queued or running.
    pub fn poll(&mut self, now: Instant, trusted: bool, user_busy: bool) -> StaleDecision {
        if !self.settings.enabled {
            self.pending = None;
            return StaleDecision::Idle;
        }
        if self.active {
            return StaleDecision::Idle;
        }
        let Some(last) = self.pending else {
            return StaleDecision::Idle;
        };
        if !trusted {
            self.pending = None;
            return StaleDecision::Idle;
        }
        let until = last + self.settings.debounce;
        if now < until {
            return StaleDecision::Waiting { until };
        }
        if user_busy {
            return StaleDecision::Deferred;
        }
        self.pending = None;
        self.active = true;
        self.cancelled_for_user = false;
        self.runs += 1;
        StaleDecision::Start(RunRequest::new(&self.root, ["--stale"]))
    }

    /// A user test run was requested. Returns `true` when the active stale run must be
    /// cancelled so the user's run is not queued behind it; its stale set runs again later.
    pub fn user_run_requested(&mut self) -> bool {
        if self.active && !self.cancelled_for_user {
            self.cancelled_for_user = true;
            return true;
        }
        false
    }

    /// The started run ended (any outcome, including a failed start).
    pub fn finished(&mut self, outcome: &Outcome, now: Instant) {
        self.active = false;
        let again = self.cancelled_for_user && *outcome == Outcome::Cancelled;
        self.cancelled_for_user = false;
        if again && self.settings.enabled && self.pending.is_none() {
            // Re-arm: Mix did not record the cancelled run, so `--stale` still selects it.
            self.pending = Some(now);
        }
    }

    /// The run could not be queued (untrusted, queue gone): drop it, do not retry.
    pub fn start_rejected(&mut self) {
        self.active = false;
        self.cancelled_for_user = false;
    }
}

/// Context for [`StaleRunner::tick`].
pub struct StaleContext<'a> {
    /// The project's job queue.
    pub queue: &'a JobQueue,
    /// The test runner.
    pub runner: &'a ExUnitRunner,
    /// The trust token; `None` in an untrusted project (nothing runs).
    pub project: Option<&'a TrustedProject>,
    /// The project's toolchain.
    pub toolchain: &'a Toolchain,
    /// Run options (env, console capacity).
    pub opts: RunOptions,
    /// Queue options (build path).
    pub job: JobOptions,
    /// A user test run is queued or running.
    pub user_busy: bool,
}

/// Drives a [`StaleScheduler`] with real [`TestJob`]s. Call [`note_save`](Self::note_save)
/// on saves, [`user_run_requested`](Self::user_run_requested) before starting a user test
/// run, [`tick`](Self::tick) at [`next_deadline`](Self::next_deadline) (and when the user's
/// run ends), and [`next_event`](Self::next_event) while a job is active.
#[derive(Debug)]
pub struct StaleRunner {
    scheduler: StaleScheduler,
    job: Option<TestJob>,
}

impl StaleRunner {
    /// A runner for the project at `root`.
    pub fn new(root: impl Into<PathBuf>, settings: StaleSettings) -> Self {
        Self {
            scheduler: StaleScheduler::new(root, settings),
            job: None,
        }
    }

    /// The policy state.
    pub fn scheduler(&self) -> &StaleScheduler {
        &self.scheduler
    }

    /// Changes the settings; cancels an active stale run when disabled.
    pub fn set_settings(&mut self, settings: StaleSettings) {
        if self.scheduler.set_settings(settings)
            && let Some(j) = &self.job
        {
            j.cancel();
        }
    }

    /// Records a save (see [`StaleScheduler::note_save`]).
    pub fn note_save(&mut self, path: &Path, now: Instant) -> bool {
        self.scheduler.note_save(path, now)
    }

    /// When to tick next.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.scheduler.next_deadline()
    }

    /// Call before starting a user test run: cancels an active stale run.
    pub fn user_run_requested(&mut self) {
        if self.scheduler.user_run_requested()
            && let Some(j) = &self.job
        {
            j.cancel();
        }
    }

    /// Starts the stale run if it is due. Returns the decision; on `Start` the job is
    /// queued and available from [`job`](Self::job).
    pub fn tick(
        &mut self,
        now: Instant,
        cx: StaleContext<'_>,
    ) -> Result<StaleDecision, SubmitError> {
        let trusted = cx.project.is_some_and(TrustedProject::is_valid);
        let d = self.scheduler.poll(now, trusted, cx.user_busy);
        if let StaleDecision::Start(req) = &d {
            let Some(project) = cx.project else {
                self.scheduler.start_rejected();
                return Ok(StaleDecision::Idle);
            };
            match TestJob::start(
                cx.queue,
                cx.runner,
                project,
                cx.toolchain,
                self.scheduler.root(),
                req.clone(),
                cx.opts,
                cx.job,
            ) {
                Ok(j) => self.job = Some(j),
                Err(e) => {
                    self.scheduler.start_rejected();
                    return Err(e);
                }
            }
        }
        Ok(d)
    }

    /// The active stale job, if any.
    pub fn job(&self) -> Option<&TestJob> {
        self.job.as_ref()
    }

    /// The next event of the active job (see [`TestJob::next_event`]); `None` when no job is
    /// active or on timeout. The terminal event updates the scheduler; the finished job stays
    /// readable through [`job`](Self::job) until the next call, which drops it (or take it
    /// with [`take_job`](Self::take_job)).
    pub fn next_event(&mut self, timeout: Duration) -> Option<TestJobEvent> {
        let job = self.job.as_mut()?;
        if job.is_finished() {
            self.job = None;
            return None;
        }
        let ev = job.next_event(timeout)?;
        match &ev {
            TestJobEvent::Finished(o) => self.scheduler.finished(o, Instant::now()),
            TestJobEvent::StartFailed(_) => self
                .scheduler
                .finished(&Outcome::StartupFailed, Instant::now()),
            _ => {}
        }
        Some(ev)
    }

    /// Takes the active or finished job (e.g. to read its model after the end).
    pub fn take_job(&mut self) -> Option<TestJob> {
        self.job.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> StaleSettings {
        StaleSettings {
            enabled: true,
            debounce: Duration::from_millis(150),
        }
    }

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn off_by_default_and_disabled_does_nothing() {
        assert!(!StaleSettings::default().enabled);
        let t0 = Instant::now();
        let mut s = StaleScheduler::new("/p", StaleSettings::default());
        assert!(!s.note_save(Path::new("/p/lib/a.ex"), t0));
        assert_eq!(s.poll(ms(t0, 1000), true, false), StaleDecision::Idle);
        // Enabled, saved, then disabled: the pending save is dropped.
        s.set_settings(on());
        assert!(s.note_save(Path::new("/p/lib/a.ex"), t0));
        assert!(!s.set_settings(StaleSettings::default()));
        s.set_settings(on());
        assert_eq!(s.poll(ms(t0, 1000), true, false), StaleDecision::Idle);
    }

    #[test]
    fn relevance() {
        let s = StaleScheduler::new("/p", on());
        for yes in [
            "/p/lib/a.ex",
            "/p/test/a_test.exs",
            "/p/apps/x/lib/b.ex",
            "/p/mix.exs",
        ] {
            assert!(s.is_relevant(Path::new(yes)), "{yes}");
        }
        for no in [
            "/p/lib/a.eex",
            "/p/README.md",
            "/p/deps/x/lib/a.ex",
            "/p/_build/test/a.ex",
            "/p/.elixir_ls/a.ex",
            "/q/lib/a.ex",
            "/p/apps/x/deps/y/a.ex",
        ] {
            assert!(!s.is_relevant(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn debounce_coalesces_saves_into_one_run() {
        let t0 = Instant::now();
        let mut s = StaleScheduler::new("/p", on());
        s.note_save(Path::new("/p/lib/a.ex"), t0);
        s.note_save(Path::new("/p/lib/b.ex"), ms(t0, 100));
        assert_eq!(s.next_deadline(), Some(ms(t0, 250)));
        assert_eq!(
            s.poll(ms(t0, 200), true, false),
            StaleDecision::Waiting { until: ms(t0, 250) }
        );
        let StaleDecision::Start(req) = s.poll(ms(t0, 250), true, false) else {
            panic!("expected a start")
        };
        assert_eq!(req, RunRequest::new("/p", ["--stale"]));
        assert!(s.is_active());
        assert_eq!(s.poll(ms(t0, 900), true, false), StaleDecision::Idle);
        s.finished(&Outcome::Passed, ms(t0, 1000));
        assert_eq!(s.poll(ms(t0, 2000), true, false), StaleDecision::Idle);
        assert_eq!(s.runs_started(), 1);
    }

    #[test]
    fn saves_during_a_run_cause_one_follow_up() {
        let t0 = Instant::now();
        let mut s = StaleScheduler::new("/p", on());
        s.note_save(Path::new("/p/lib/a.ex"), t0);
        assert!(matches!(
            s.poll(ms(t0, 150), true, false),
            StaleDecision::Start(_)
        ));
        for i in 0..5 {
            s.note_save(Path::new("/p/lib/a.ex"), ms(t0, 200 + i * 10));
        }
        // No overlap: nothing starts while the run is active.
        assert_eq!(s.poll(ms(t0, 1000), true, false), StaleDecision::Idle);
        assert_eq!(s.next_deadline(), None);
        s.finished(&Outcome::Failed, ms(t0, 1100));
        assert!(matches!(
            s.poll(ms(t0, 1100), true, false),
            StaleDecision::Start(_)
        ));
        s.finished(&Outcome::Passed, ms(t0, 2000));
        assert_eq!(s.poll(ms(t0, 3000), true, false), StaleDecision::Idle);
        assert_eq!(s.runs_started(), 2);
    }

    #[test]
    fn user_runs_defer_and_cancel_stale_runs() {
        let t0 = Instant::now();
        let mut s = StaleScheduler::new("/p", on());
        // A user run is queued or running: the stale run waits.
        s.note_save(Path::new("/p/lib/a.ex"), t0);
        assert_eq!(s.poll(ms(t0, 500), true, true), StaleDecision::Deferred);
        assert!(!s.user_run_requested(), "nothing active to cancel");
        // The user run ends: the stale run starts.
        assert!(matches!(
            s.poll(ms(t0, 900), true, false),
            StaleDecision::Start(_)
        ));
        // A user run is requested while the stale run is active: cancel it (once).
        assert!(s.user_run_requested());
        assert!(!s.user_run_requested());
        s.finished(&Outcome::Cancelled, ms(t0, 1000));
        // Re-armed, but deferred while the user's run is busy.
        assert_eq!(s.poll(ms(t0, 1200), true, true), StaleDecision::Deferred);
        assert!(matches!(
            s.poll(ms(t0, 3000), true, false),
            StaleDecision::Start(_)
        ));
        // A stale run cancelled for another reason (the user's cancel button) is not re-armed.
        s.finished(&Outcome::Cancelled, ms(t0, 3100));
        assert_eq!(s.poll(ms(t0, 9000), true, false), StaleDecision::Idle);
    }

    #[test]
    fn untrusted_never_runs_and_forgets() {
        let t0 = Instant::now();
        let mut s = StaleScheduler::new("/p", on());
        s.note_save(Path::new("/p/lib/a.ex"), t0);
        assert_eq!(s.poll(ms(t0, 500), false, false), StaleDecision::Idle);
        // Trust granted later: the untrusted save is not replayed.
        assert_eq!(s.poll(ms(t0, 600), true, false), StaleDecision::Idle);
        assert_eq!(s.runs_started(), 0);
    }

    #[test]
    fn disabling_cancels_an_active_run() {
        let t0 = Instant::now();
        let mut s = StaleScheduler::new("/p", on());
        s.note_save(Path::new("/p/lib/a.ex"), t0);
        assert!(matches!(
            s.poll(ms(t0, 150), true, false),
            StaleDecision::Start(_)
        ));
        assert!(s.set_settings(StaleSettings::default()));
        s.finished(&Outcome::Cancelled, ms(t0, 200));
        assert_eq!(s.poll(ms(t0, 900), true, false), StaleDecision::Idle);
    }
}
