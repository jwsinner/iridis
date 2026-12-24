//! Tests in the GUI (Phase D, W2; tickets D-01–D-04 GUI parts; ADRs 0270–0275).
//!
//! [`TestsService`] owns the open project's test state ([`shared::Shared`]: the
//! `ide_exunit::Catalog`, re-discovery, the runs) and everything that changes it:
//!
//! - **Discovery (D-01).** On open, the catalog is built from the application model
//!   (provisional first) and every test file is discovered off the UI thread; a probed
//!   model with other apps rebuilds it. Saves and typing pauses in test files re-discover
//!   that file (skipped when the content is unchanged). Text only: works untrusted.
//! - **Runs (D-02).** [`TestsService::run`] maps a [`Target`] to its exact command
//!   ([`Catalog::command`]), checks trust and the toolchain (a reason otherwise, shown on
//!   the disabled action), and starts an `ide_exunit::TestJob` through the C-05 queue
//!   (reserve; start on grant). A driver thread per job folds its events into the catalog
//!   ([`driver`]); the UI thread is woken once per burst and draws once per frame.
//! - **Stale runs (D-04).** With the setting on (off by default, persisted), saves feed
//!   an `ide_exunit::StaleScheduler`; when its debounce ends, `mix test --stale` runs the
//!   same way, deferred while a user run is queued or running and cancelled when the user
//!   starts one. Never without a trust token.
//! - **Failure views (D-03).** [`TestsService::failure_view`] builds the cockpit data of a
//!   node's latest result off the UI thread (from the run's parked job, or by asking a
//!   running driver).
//!
//! Views ([`nav::TestsNav`], [`dock`], the gutter, the status item) read the shared state
//! under its lock for what they draw, and redraw on [`TestsEvent::Changed`].

pub mod dock;
mod driver;
pub mod failure;
pub mod gutter;
pub mod nav;
pub mod shared;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_exunit::{
    Catalog, DebugRun, ExUnitRunner, FailureView, FormatterCache, FrameContext, JobOptions, Limits,
    NodeId, Outcome, RerunCommand, ResultStatus, RunOptions, RunReason, RunRequest, StaleDecision,
    StaleScheduler, StaleSettings, Target, TargetCommand, TestJob, TestRecord, TestRun,
};
use ide_mix::jobs::{JobEvent, JobId};
use ide_mix::project::ProjectModel;
use ide_mix::{Toolchain, TrustedProject};

use crate::perf::{self, Phase};
use crate::services::{job_queue, supervisor};
use shared::{LiveCounts, RunEntry, RunPhase, Shared, SharedRef, View, lock};

/// Why a run action is disabled in an untrusted folder (ADR 0135 wording).
pub const UNTRUSTED: &str = "Trust this folder to run project code";

/// What changed, for the views.
pub enum TestsEvent {
    /// The shared state changed. `structure`: nodes were added, removed or moved (rebuild
    /// rows); otherwise only results, live states or runs changed (repaint).
    Changed {
        /// Rebuild the rows.
        structure: bool,
    },
    /// A run was requested (the workspace opens the run dock).
    RunRequested,
}

/// The run context of a trusted project with a usable toolchain and a prepared formatter.
#[derive(Clone)]
struct Runnable {
    token: TrustedProject,
    toolchain: Arc<Toolchain>,
}

/// The open project's tests. See the module docs.
pub struct TestsService {
    shared: SharedRef,
    root: Option<PathBuf>,
    /// Apps of the model the catalog was built from (rebuild only when they change).
    apps_key: Vec<(String, PathBuf, Vec<String>)>,
    umbrella: bool,
    /// A custom build path: (base, per environment) — `base/<env>` when per environment,
    /// else `base` for every environment.
    build_path: Option<(PathBuf, bool)>,
    /// Set once the toolchain is resolved, usable and the formatter is ready.
    runnable: Option<Runnable>,
    /// Why runs are not possible (when `runnable` is `None`).
    not_runnable: SharedString,
    trusted: bool,
    runner: Option<ExUnitRunner>,
    stale: StaleScheduler,
    stale_job: Option<JobId>,
    stale_timer: Option<Task<()>>,
    settings: crate::settings::Settings,
    last_target: Option<(Target, SharedString)>,
    seen: (u64, u64, u64),
    wake_tx: async_channel::Sender<()>,
    _wake_task: Task<()>,
    discover_task: Option<Task<()>>,
    /// Discovery of the first catalog of this project finished (`ttw.s2`).
    ready: bool,
    /// When the last save was issued (s2f.test log line).
    last_save: Option<Instant>,
    _job_events: Option<Task<()>>,
    /// A run ended and its result is not drawn yet (`s2f.test`).
    shown_pending: bool,
}

impl EventEmitter<TestsEvent> for TestsService {}

impl TestsService {
    /// No project.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (wake_tx, wake) = async_channel::bounded::<()>(1);
        let wake_task = cx.spawn(async move |this, cx| {
            while wake.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.pull(cx)).is_err() {
                    break;
                }
            }
        });
        // Queue states (queued position, "waiting for Mix") of test jobs.
        let rx = job_queue().subscribe();
        let (jtx, jrx) = async_channel::unbounded::<JobEvent>();
        let _ = std::thread::Builder::new()
            .name("iridis-test-jobs".into())
            .spawn(move || {
                while let Ok(ev) = rx.recv() {
                    if jtx.send_blocking(ev).is_err() {
                        break;
                    }
                }
            });
        let job_events = cx.spawn(async move |this, cx| {
            while let Ok(ev) = jrx.recv().await {
                if this.update(cx, |this, cx| this.job_event(ev, cx)).is_err() {
                    break;
                }
            }
        });
        cx.on_app_quit(|this: &mut Self, _| {
            this.cancel_all();
            async {}
        })
        .detach();
        let settings = crate::settings::Settings::load();
        Self {
            shared: Arc::new(std::sync::Mutex::new(Shared::new(Catalog::new(
                PathBuf::new(),
                false,
                Vec::new(),
            )))),
            root: None,
            apps_key: Vec::new(),
            umbrella: false,
            build_path: None,
            runnable: None,
            not_runnable: UNTRUSTED.into(),
            trusted: false,
            runner: None,
            stale: StaleScheduler::new(PathBuf::new(), stale_settings(&settings)),
            stale_job: None,
            stale_timer: None,
            settings,
            last_target: None,
            seen: (0, 0, 0),
            wake_tx,
            _wake_task: wake_task,
            discover_task: None,
            ready: false,
            last_save: None,
            _job_events: Some(job_events),
            shown_pending: false,
        }
    }

    /// The shared state (views read it under its lock).
    pub fn shared(&self) -> SharedRef {
        self.shared.clone()
    }

    /// Whether the first discovery of the open project finished.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Whether stale runs on save are on.
    pub fn stale_enabled(&self) -> bool {
        self.settings.stale_on_save
    }

    /// Whether the open folder is trusted.
    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// Why a run cannot start now, if it cannot.
    pub fn blocked(&self) -> Option<SharedString> {
        self.runnable.is_none().then(|| self.not_runnable.clone())
    }

    /// The project's tests for `model` (provisional, probed or file mode). The first call
    /// for a root (or one whose apps differ) builds a new catalog and discovers every test
    /// file off the UI thread; otherwise nothing changes (results are kept).
    pub fn set_model(&mut self, model: &ProjectModel, cx: &mut Context<Self>) {
        let key: Vec<(String, PathBuf, Vec<String>)> = model
            .apps
            .iter()
            .map(|a| (a.name.clone(), a.dir.clone(), a.test_paths.clone()))
            .collect();
        self.build_path = model
            .probe
            .as_ref()
            .and_then(|p| custom_build_path(&p.build_path, &p.mix_env, &model.root));
        let same_root = self.root.as_deref() == Some(model.root.as_path());
        if same_root && key == self.apps_key && model.umbrella == self.umbrella {
            return;
        }
        if !same_root {
            self.cancel_all();
            self.ready = false;
            self.last_target = None;
        }
        self.root = Some(model.root.clone());
        self.stale = StaleScheduler::new(model.root.clone(), stale_settings(&self.settings));
        self.stale_job = None;
        self.stale_timer = None;
        self.apps_key = key;
        self.umbrella = model.umbrella;
        let model = model.clone();
        self.spawn_discovery(move || Some(discover(model)), false, cx);
    }

    /// The folder `root` was opened: discover its tests at once from the files' application
    /// model (the same detection the services do), without waiting for their model event;
    /// `set_model` with the same apps then keeps the result (`ttw.s2`). `prefetched`: the
    /// discovery `main()` started for the startup folder.
    pub fn open(
        &mut self,
        root: PathBuf,
        prefetched: Option<std::sync::mpsc::Receiver<Discovered>>,
        cx: &mut Context<Self>,
    ) {
        self.cancel_all();
        self.ready = false;
        self.last_target = None;
        self.root = Some(root.clone());
        self.apps_key.clear();
        self.stale = StaleScheduler::new(root.clone(), stale_settings(&self.settings));
        self.stale_job = None;
        self.stale_timer = None;
        match prefetched {
            // Usually done by now (a few ms on the prefetch thread): no task round trip.
            Some(rx) => match rx.try_recv() {
                Ok(d) => self.apply_discovered(d, true, cx),
                Err(_) => self.spawn_discovery(move || rx.recv().ok(), true, cx),
            },
            None => self.spawn_discovery(
                move || Some(discover(ide_mix::project::files::detect(&root))),
                true,
                cx,
            ),
        }
    }

    /// Takes the catalog `work()` builds off the UI thread. `from_files`: the early
    /// discovery of [`open`](Self::open), dropped if a model arrived meanwhile.
    fn spawn_discovery(
        &mut self,
        work: impl FnOnce() -> Option<Discovered> + Send + 'static,
        from_files: bool,
        cx: &mut Context<Self>,
    ) {
        self.discover_task = Some(cx.spawn(async move |this, cx| {
            let Some(d) = cx.background_executor().spawn(async move { work() }).await else {
                return;
            };
            this.update(cx, |this, cx| this.apply_discovered(d, from_files, cx))
                .ok();
        }));
    }

    fn apply_discovered(&mut self, d: Discovered, from_files: bool, cx: &mut Context<Self>) {
        if from_files {
            if !self.apps_key.is_empty() || self.root.as_ref() != Some(&d.root) {
                return; // a model arrived first: its discovery is the one kept
            }
            self.apps_key = d.key;
            self.umbrella = d.umbrella;
        }
        let tests = d.catalog.nodes().iter().filter(|n| n.is_test()).count();
        log::info!(
            "tests: {} test file(s), {tests} test(s) discovered in {:.1} ms",
            d.files,
            d.ms
        );
        {
            let mut s = lock(&self.shared);
            // Runs of the previous catalog of this root stay listed in the dock; their
            // results are not carried over (the apps changed).
            s.catalog = d.catalog;
            s.generation += 1;
        }
        self.ready = true;
        self.seen = (u64::MAX, u64::MAX, u64::MAX);
        self.pull(cx);
    }

    /// The folder closed or changed: forget everything (runs are cancelled).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.cancel_all();
        self.root = None;
        self.apps_key.clear();
        self.ready = false;
        self.runnable = None;
        self.trusted = false;
        self.not_runnable = UNTRUSTED.into();
        self.discover_task = None;
        {
            let mut s = lock(&self.shared);
            *s = Shared::new(Catalog::new(PathBuf::new(), false, Vec::new()));
        }
        cx.emit(TestsEvent::Changed { structure: true });
    }

    /// Trust and toolchain state from the project services. `runnable`: the trusted
    /// token and resolved toolchain once the formatter is ready; `why` otherwise.
    pub fn set_runnable(
        &mut self,
        trusted: bool,
        runnable: Option<(TrustedProject, Arc<Toolchain>)>,
        why: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.trusted = trusted;
        self.runnable = runnable.map(|(token, toolchain)| Runnable { token, toolchain });
        self.not_runnable = if trusted { why } else { UNTRUSTED.into() };
        if self.runnable.is_some() && self.runner.is_none() {
            self.runner = crate::paths::cache_dir()
                .map(|c| ExUnitRunner::new(supervisor(), FormatterCache::new(c)));
        }
        if !trusted {
            // Revoked: nothing of the project keeps running (the queue drops queued ones).
            self.cancel_all();
        }
        cx.emit(TestsEvent::Changed { structure: false });
    }

    /// The command `target` runs, or why it has none. `unsaved`: test files with unsaved
    /// changes that the run uses as they are on disk (Run Without Saving); their tests are
    /// selected by name, since the catalog's lines are the editor's (ADR 1160).
    pub fn command(
        &self,
        target: Target,
        unsaved: &[PathBuf],
    ) -> Result<TargetCommand, SharedString> {
        let mut s = lock(&self.shared);
        s.flush_pending();
        let unsaved = file_ids(&s.catalog, unsaved);
        s.catalog
            .command_for(target, &unsaved)
            .map_err(|e| SharedString::from(e.to_string()))
    }

    /// A **Rerun test** command of an earlier result against the sources as they are now
    /// ([`ide_exunit::Catalog::relocate`]): an edit that moved the test moves the location
    /// with it; a renamed or removed test is refused rather than running another one.
    /// `unsaved` as for [`command`](Self::command).
    pub fn relocate(
        &self,
        cmd: &RerunCommand,
        unsaved: &[PathBuf],
    ) -> Result<RerunCommand, SharedString> {
        let mut s = lock(&self.shared);
        s.flush_pending();
        let unsaved = file_ids(&s.catalog, unsaved);
        s.catalog.relocate_for(cmd, &unsaved).map_err(|e| match e {
            ide_exunit::TargetError::Gone => SharedString::new_static(
                "This test is no longer in its file (renamed or removed): run the file instead",
            ),
            e => SharedString::from(e.to_string()),
        })
    }

    /// Starts `target` (`title` names it in the dock). Returns why it could not, and then
    /// nothing was queued.
    pub fn run(
        &mut self,
        target: Target,
        title: impl Into<SharedString>,
        unsaved: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Result<JobId, SharedString> {
        let title = title.into();
        let cmd = self.command(target, unsaved)?;
        let id = self.start(
            cmd.request.clone(),
            cmd.note,
            RunReason::User,
            title.clone(),
            RunOptions::default(),
            cx,
        )?;
        self.last_target = Some((target, title));
        Ok(id)
    }

    /// Starts `target` under the debugger (DBG-08): `mix test` with `+D`, the runtime
    /// helper and the test-module capture ([`ide_exunit::debug`]). The caller checked the
    /// OTP version and holds the helper's listener. Not remembered as the last target
    /// (Rerun Last runs without the debugger).
    pub fn debug(
        &mut self,
        target: Target,
        title: impl Into<SharedString>,
        debug: DebugRun,
        unsaved: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Result<JobId, SharedString> {
        if !debuggable(target) {
            return Err("Debug runs one test file at a time: pick a file, module or test".into());
        }
        let cmd = self.command(target, unsaved)?;
        let opts = RunOptions {
            debug: Some(debug),
            ..RunOptions::default()
        };
        self.start(
            cmd.request.clone(),
            cmd.note,
            RunReason::User,
            title.into(),
            opts,
            cx,
        )
    }

    /// The OTP release of the project's toolchain, when runs are possible: (major, full).
    pub fn otp(&self) -> Option<(u32, String)> {
        let rc = self.runnable.as_ref()?;
        let otp = rc.toolchain.versions.otp.as_ref()?;
        Some((otp.major, otp.full.clone()))
    }

    /// Whether run `id` is over (or unknown).
    pub fn is_over(&self, id: JobId) -> bool {
        lock(&self.shared).run(id).is_none_or(|r| r.phase.is_over())
    }

    /// Runs the last target again (`unsaved` as for [`command`](Self::command)).
    pub fn rerun_last(
        &mut self,
        unsaved: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Result<JobId, SharedString> {
        let Some((t, title)) = self.last_target.clone() else {
            return Err("No test run yet in this session".into());
        };
        self.run(t, title, unsaved, cx)
    }

    /// Runs `request` exactly (a rerun action of the cockpit: same seed).
    pub fn run_request(
        &mut self,
        request: RunRequest,
        title: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Result<JobId, SharedString> {
        self.start(
            request,
            None,
            RunReason::User,
            title.into(),
            RunOptions::default(),
            cx,
        )
    }

    fn start(
        &mut self,
        request: RunRequest,
        note: Option<String>,
        reason: RunReason,
        title: SharedString,
        opts: RunOptions,
        cx: &mut Context<Self>,
    ) -> Result<JobId, SharedString> {
        let (Some(rc), Some(runner), Some(root)) = (
            self.runnable.clone(),
            self.runner.clone(),
            self.root.clone(),
        ) else {
            return Err(self.not_runnable.clone());
        };
        if reason == RunReason::User && self.stale.user_run_requested() {
            // The user's run must not queue behind a stale run (ADR 0255).
            self.cancel_job(self.stale_job);
        }
        let app = {
            let s = lock(&self.shared);
            s.catalog
                .app_of(&request.cwd)
                .filter(|_| s.catalog.is_umbrella())
                .map(|a| s.catalog.app(a).name.clone())
        };
        let job_opts = JobOptions {
            app,
            source_version: None,
            build_path: self.build_path_for("test"),
        };
        let command = SharedString::from(display_command(&request));
        let job = TestJob::start(
            &job_queue(),
            &runner,
            &rc.token,
            &rc.toolchain,
            &root,
            request.clone(),
            opts,
            job_opts,
        )
        .map_err(|e| SharedString::from(e.to_string()))?;
        let id = job.id();
        let (rtx, rrx) = std::sync::mpsc::channel();
        let entry_cancel = job.canceller();
        let position = match job.state() {
            Some(ide_mix::jobs::JobState::Queued { position, .. }) => Some(position),
            _ => None,
        };
        let seq = {
            let mut s = lock(&self.shared);
            let seq = s.catalog.begin_run(id.0, &request, reason);
            s.push_run(RunEntry {
                id,
                seq,
                reason,
                title,
                command,
                cwd: request.cwd.clone(),
                note: note.map(SharedString::from),
                phase: match position {
                    Some(position) => RunPhase::Queued { position },
                    None => RunPhase::Running,
                },
                counts: LiveCounts::default(),
                output: shared::OutputTail::default(),
                seed: None,
                requested: Instant::now(),
                started: None,
                ended: None,
                cancel: entry_cancel,
                requests: Some(rtx),
                job: None,
                lost: 0,
            });
            seq
        };
        log::info!(
            "tests: {} run {id} queued: {} (in {})",
            if reason == RunReason::Stale {
                "stale"
            } else {
                "user"
            },
            display_command(&request),
            request.cwd.display()
        );
        driver::spawn(job, id, seq, self.shared.clone(), rrx, self.wake_tx.clone());
        if reason == RunReason::Stale {
            self.stale_job = Some(id);
        } else {
            cx.emit(TestsEvent::RunRequested);
        }
        cx.emit(TestsEvent::Changed { structure: false });
        Ok(id)
    }

    /// Cancels run `id` (queued: withdrawn; running: stopped). Never reported as a pass.
    pub fn cancel(&mut self, id: JobId) {
        self.cancel_job(Some(id));
    }

    fn cancel_job(&self, id: Option<JobId>) {
        let Some(id) = id else { return };
        if let Some(r) = lock(&self.shared).run(id) {
            r.cancel.cancel();
        }
    }

    /// Cancels every run that is not over.
    pub fn cancel_all(&mut self) {
        let s = lock(&self.shared);
        for r in s.runs.iter().filter(|r| !r.phase.is_over()) {
            r.cancel.cancel();
        }
    }

    /// The newest run that is not over, if any.
    pub fn active_run(&self) -> Option<JobId> {
        lock(&self.shared)
            .runs
            .iter()
            .rev()
            .find(|r| !r.phase.is_over())
            .map(|r| r.id)
    }

    /// A file was saved: re-discover it if it is a test file (from `text`, the saved
    /// buffer), and note it for stale runs.
    pub fn saved(&mut self, path: &Path, text: Option<String>, cx: &mut Context<Self>) {
        self.last_save = Some(Instant::now());
        if let Some(text) = text {
            self.rediscover(path.to_owned(), text, cx);
        }
        if self.stale.note_save(path, Instant::now()) {
            self.schedule_stale(cx);
        }
    }

    /// An open test file's text after a typing pause (or a disk change): re-discover it.
    pub fn rediscover(&mut self, path: PathBuf, text: String, cx: &mut Context<Self>) {
        if !is_test_file(&path) || self.root.as_ref().is_none_or(|r| !path.starts_with(r)) {
            return;
        }
        {
            let mut s = lock(&self.shared);
            s.pending.retain(|(p, _)| *p != path);
            s.pending.push((path, text));
        }
        let shared = self.shared.clone();
        let wake = self.wake_tx.clone();
        cx.background_executor()
            .spawn(async move {
                lock(&shared).flush_pending();
                let _ = wake.try_send(());
            })
            .detach();
    }

    /// Turns stale runs on save on or off (persisted). Off cancels an active stale run.
    pub fn set_stale_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.settings.stale_on_save == on {
            return;
        }
        self.settings.stale_on_save = on;
        if self.stale.set_settings(stale_settings(&self.settings)) {
            self.cancel_job(self.stale_job);
        }
        cx.background_executor()
            .spawn(async move { crate::settings::Settings::update(|s| s.stale_on_save = on) })
            .detach();
        cx.emit(TestsEvent::Changed { structure: false });
    }

    /// For perf runs only: stale runs on, without touching the saved settings.
    pub fn enable_stale_for_perf(&mut self) {
        self.settings.stale_on_save = true;
        self.stale.set_settings(stale_settings(&self.settings));
    }

    /// The status bar's tests item: the active run's progress, else the stale state, else
    /// the failing count (`true`: something failed). `None` before anything is known.
    pub fn status_text(&self) -> Option<(SharedString, bool)> {
        let busy = job_queue().user_work_running() > 0;
        let yields = if busy {
            " · Expert yields to your build"
        } else {
            ""
        };
        {
            let s = lock(&self.shared);
            if let Some(r) = s.runs.iter().rev().find(|r| !r.phase.is_over()) {
                let text = match &r.phase {
                    RunPhase::Running if r.counts.announced > 0 => format!(
                        "Tests: {}/{} ({} failed){yields}",
                        r.counts.done(),
                        r.counts.announced,
                        r.counts.failed
                    ),
                    p => format!("Tests: {}{yields}", p.label()),
                };
                return Some((text.into(), r.counts.failed > 0));
            }
        }
        if let Some(st) = self.stale_status() {
            return Some((st, false));
        }
        let s = lock(&self.shared);
        let last = s.runs.last()?;
        let failing = s.catalog.failures().count();
        let text = match &last.phase {
            _ if failing > 0 => format!("Tests: {failing} failing"),
            RunPhase::Finished(ide_exunit::Outcome::Passed) => "Tests: all passed".to_owned(),
            RunPhase::Finished(o) => format!("Tests: last run: {}", shared::outcome_label(*o)),
            RunPhase::StartFailed(_) => "Tests: last run did not start".to_owned(),
            p => format!("Tests: {}", p.label()),
        };
        let failing = failing > 0
            || matches!(
                last.phase,
                RunPhase::StartFailed(_)
                    | RunPhase::Finished(
                        ide_exunit::Outcome::StartupFailed
                            | ide_exunit::Outcome::Interrupted
                            | ide_exunit::Outcome::Incomplete
                    )
            );
        Some((text.into(), failing))
    }

    /// The stale state for the status bar: `Some(text)` while saves wait or a stale run is
    /// queued or running.
    pub fn stale_status(&self) -> Option<SharedString> {
        if !self.settings.stale_on_save {
            return None;
        }
        if let Some(id) = self.stale_job {
            let s = lock(&self.shared);
            if let Some(r) = s.run(id).filter(|r| !r.phase.is_over()) {
                return Some(match &r.phase {
                    RunPhase::Running => format!(
                        "Stale tests: {} passed, {} failed",
                        r.counts.passed, r.counts.failed
                    )
                    .into(),
                    p => format!("Stale tests: {}", p.label()).into(),
                });
            }
        }
        self.stale
            .is_pending()
            .then(|| SharedString::new_static("Stale tests: waiting for saves to settle"))
    }

    fn schedule_stale(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.stale.next_deadline() else {
            return;
        };
        self.stale_timer = Some(cx.spawn(async move |this, cx| {
            let wait = deadline.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            this.update(cx, |this, cx| {
                this.stale_timer = None;
                this.tick_stale(cx)
            })
            .ok();
        }));
    }

    fn tick_stale(&mut self, cx: &mut Context<Self>) {
        let trusted = self.runnable.as_ref().is_some_and(|r| r.token.is_valid());
        let user_busy = lock(&self.shared).user_busy();
        match self.stale.poll(Instant::now(), trusted, user_busy) {
            StaleDecision::Start(req) => {
                // Saves Mix's whole-second mtimes could miss are re-stamped by the run's
                // driver thread before `mix test` starts (Q-02, ADR 0630).
                let opts = RunOptions {
                    restamp: self.stale.take_restamp(),
                    ..RunOptions::default()
                };
                if let Err(why) = self.start(
                    req,
                    None,
                    RunReason::Stale,
                    "Stale tests (on save)".into(),
                    opts,
                    cx,
                ) {
                    log::info!("stale run not started: {why}");
                    self.stale.start_rejected();
                }
            }
            StaleDecision::Waiting { .. } => self.schedule_stale(cx),
            StaleDecision::Deferred | StaleDecision::Idle => {}
        }
    }

    /// Drains what the drivers changed: views redraw, stale runs move on, ended runs are
    /// logged. Called when a driver wakes the UI thread (at most once per burst).
    fn pull(&mut self, cx: &mut Context<Self>) {
        let (generation, structure, results, ended) = {
            let mut s = lock(&self.shared);
            let ended = s.ended_undrawn.take();
            (
                s.generation,
                s.catalog.structure_version(),
                s.catalog.results_version(),
                ended.map(|(seq, reason)| {
                    let r = s.run_of_seq(seq);
                    (
                        seq,
                        reason,
                        r.map(|r| r.id),
                        r.and_then(|r| match &r.phase {
                            RunPhase::Finished(o) => Some(*o),
                            _ => None,
                        })
                        .unwrap_or(Outcome::StartupFailed),
                        r.map(|r| r.counts).unwrap_or_default(),
                        r.and_then(|r| r.started.zip(r.ended))
                            .map(|(a, b)| b.saturating_duration_since(a)),
                    )
                }),
            )
        };
        if let Some((_, reason, id, outcome, counts, ran)) = ended {
            self.shown_pending = true;
            log::info!(
                "tests: run {} ended: {} ({} passed, {} failed, {} skipped, {} excluded; \
                 mix test {:.0} ms)",
                id.map_or_else(String::new, |i| i.to_string()),
                shared::outcome_label(outcome),
                counts.passed,
                counts.failed,
                counts.skipped,
                counts.excluded,
                ran.map_or(0.0, |d| d.as_secs_f64() * 1000.0)
            );
            if let Some(stats) = shared::take_stats() {
                log::info!("tests ui: {stats}");
            }
            if reason == RunReason::Stale && self.stale_job == id {
                self.stale_job = None;
                self.stale.finished(&outcome, Instant::now());
            }
            // A deferred or re-armed stale run may go now.
            if self.stale.is_pending() {
                self.schedule_stale(cx);
                if self
                    .stale
                    .next_deadline()
                    .is_some_and(|d| d <= Instant::now())
                {
                    self.tick_stale(cx);
                }
            }
        }
        let now = (generation, structure, results);
        if now == self.seen {
            return;
        }
        let structure_changed = now.1 != self.seen.1;
        self.seen = now;
        cx.emit(TestsEvent::Changed {
            structure: structure_changed,
        });
    }

    /// Queue state changes of test jobs: queued position, waiting for Mix, resumed.
    fn job_event(&mut self, ev: JobEvent, cx: &mut Context<Self>) {
        let mut s = lock(&self.shared);
        let changed = match ev {
            JobEvent::Queued { id, position, .. } => s.run_mut(id).is_some_and(|r| {
                r.phase = RunPhase::Queued { position };
                true
            }),
            JobEvent::WaitingForMix { id, lock, held_by } => s.run_mut(id).is_some_and(|r| {
                if !r.phase.is_over() {
                    r.phase = RunPhase::WaitingForMix { lock, held_by };
                }
                true
            }),
            JobEvent::Resumed { id } | JobEvent::Started { id, .. } => {
                s.run_mut(id).is_some_and(|r| {
                    if !r.phase.is_over() {
                        r.phase = RunPhase::Running;
                    }
                    true
                })
            }
            // Only warm-on-open jobs yield (C-08); test runs are user jobs.
            JobEvent::Yielded { .. } | JobEvent::Finished(_) => false,
        };
        if changed {
            s.generation += 1;
            drop(s);
            cx.emit(TestsEvent::Changed { structure: false });
        }
    }

    /// The cockpit view of `node`'s latest result, built off the UI thread; `done` gets it
    /// (or why there is none) on the UI thread.
    pub fn failure_view(
        &mut self,
        node: NodeId,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<View, SharedString>, &mut Context<Self>) + 'static,
    ) {
        let elixir_root = self
            .runnable
            .as_ref()
            .and_then(|r| FrameContext::elixir_root_of(&r.toolchain));
        let shared = self.shared.clone();
        let (tx, rx) = async_channel::bounded::<Result<View, SharedString>>(1);
        cx.background_executor()
            .spawn(async move {
                let r = build_view(&shared, node, elixir_root, &tx);
                if let Some(r) = r {
                    let _ = tx.send_blocking(r);
                }
            })
            .detach();
        cx.spawn(async move |this, cx| {
            if let Ok(r) = rx.recv().await {
                this.update(cx, |this, cx| done(this, r, cx)).ok();
            }
        })
        .detach();
    }

    /// When the oldest change not drawn yet was folded (cleared by the call).
    pub fn take_undrawn(&self) -> Option<Instant> {
        lock(&self.shared).undrawn_since.take()
    }

    /// Whether a run ended whose result was not drawn yet (cleared by the call): the
    /// workspace then calls [`result_drawn`](Self::result_drawn) after the next frame.
    pub fn take_shown_pending(&mut self) -> bool {
        std::mem::take(&mut self.shown_pending)
    }

    /// The build path for `mix_env` when the project sets a custom one (`None`: Mix's
    /// default `_build/<env>`, which the queue computes itself).
    pub fn build_path_for(&self, mix_env: &str) -> Option<PathBuf> {
        let b = self.build_path.as_ref()?;
        Some(match &b.1 {
            true => b.0.join(mix_env),
            false => b.0.clone(),
        })
    }

    /// In an umbrella: the child application `path` is in (name, directory).
    pub fn umbrella_app_of(&self, path: &Path) -> Option<(String, PathBuf)> {
        if !self.umbrella {
            return None;
        }
        let s = lock(&self.shared);
        let a = s.catalog.app_of(path)?;
        let app = s.catalog.app(a);
        Some((app.name.clone(), app.dir.clone()))
    }

    /// The catalog's file for `path`, if it is a discovered test file.
    pub fn file_id(&self, path: &Path) -> Option<ide_exunit::FileId> {
        lock(&self.shared).catalog.file_id(path)
    }

    /// Files changed on disk (not open in a tab): re-discover the test files among them,
    /// forget deleted ones; `rescan`: everything may have changed (rediscover all).
    pub fn disk_changed(&mut self, paths: Vec<PathBuf>, rescan: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| is_test_file(p) && p.starts_with(&root))
            .collect();
        if paths.is_empty() && !rescan {
            return;
        }
        let shared = self.shared.clone();
        let wake = self.wake_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let texts: Vec<(PathBuf, Option<Vec<u8>>)> = paths
                    .into_iter()
                    .map(|p| {
                        let t = std::fs::read(&p).ok();
                        (p, t)
                    })
                    .collect();
                let mut s = lock(&shared);
                let s = &mut *s;
                for (p, t) in texts {
                    match t {
                        Some(t) => {
                            s.catalog.discover_file(&mut s.discoverer, &p, &t);
                        }
                        None => s.catalog.remove_file(&p),
                    }
                }
                if rescan {
                    s.catalog.discover_all(&mut s.discoverer);
                }
                s.generation += 1;
                let _ = wake.try_send(());
            })
            .detach();
    }

    /// Marks [`Phase::TestResultShown`] when a views' frame showing an ended run was drawn
    /// (`s2f.test`), and logs the save → shown time.
    pub fn result_drawn(&mut self, cx: &mut App) {
        if let Some(t) = self.last_save.take() {
            log::info!(
                "s2f.test: result shown {:.0} ms after the save",
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
        perf::reached(Phase::TestResultShown, cx);
    }
}

/// A catalog with every test file discovered (blocking; off the UI thread).
pub struct Discovered {
    catalog: Catalog,
    files: usize,
    key: Vec<(String, PathBuf, Vec<String>)>,
    umbrella: bool,
    root: PathBuf,
    ms: f64,
}

/// Builds `model`'s catalog and discovers every test file (blocking; text only, so it runs
/// for untrusted folders too). `main()` starts it for the startup folder (`prefetch`).
pub fn discover(model: ProjectModel) -> Discovered {
    let t0 = Instant::now();
    let key = model
        .apps
        .iter()
        .map(|a| (a.name.clone(), a.dir.clone(), a.test_paths.clone()))
        .collect();
    let mut catalog = Catalog::from_project(&model);
    let mut d = ide_exunit::Discoverer::new();
    let files = catalog.discover_all(&mut d);
    Discovered {
        catalog,
        files,
        key,
        umbrella: model.umbrella,
        root: model.root,
        ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Builds the view of `node`'s latest result. Returns `None` when a running driver was
/// asked to send it (through `tx`).
fn build_view(
    shared: &SharedRef,
    node: NodeId,
    elixir_root: Option<PathBuf>,
    tx: &async_channel::Sender<Result<View, SharedString>>,
) -> Option<Result<View, SharedString>> {
    let s = lock(shared);
    let n = s.catalog.node(node);
    let Some(last) = n.result.clone() else {
        return Some(Err("This test has not run yet".into()));
    };
    let ctx = FrameContext::from_catalog(&s.catalog, elixir_root);
    let module = s.catalog.str(n.module).to_owned();
    let name = s.catalog.str(n.name).to_owned();
    let run_id = s.catalog.run(last.run).run_id;
    let entry = s.runs.iter().find(|r| r.id.0 == run_id);
    if let Some(job) = entry.and_then(|r| r.job.as_ref()) {
        return Some(view_from_job(job, &module, &name, last.record, &ctx));
    }
    if let Some(req) = entry.and_then(|r| r.requests.clone()) {
        let tx = tx.clone();
        let (m, nm, c) = (module.clone(), name.clone(), ctx.clone());
        let record = last.record;
        let sent = req.send(Box::new(move |job: &TestJob| {
            let _ = tx.send_blocking(view_from_job(job, &m, &nm, record, &c));
        }));
        if sent.is_ok() {
            return None;
        }
    }
    // The run is no longer kept: the result's own data (no console, no seed).
    let Some(result) = last.result.clone() else {
        return Some(Err(
            "The run that produced this result is no longer kept".into()
        ));
    };
    let request = s.catalog.run(last.run).request.clone();
    drop(s);
    let model = TestRun::new(run_id, request);
    let record = TestRecord {
        key: ide_exunit::TestKey {
            module,
            name,
            file: result.id.file.clone(),
            line: result.id.line,
        },
        suite: 0,
        describe: result.id.describe.clone(),
        status: match last.status {
            ResultStatus::Passed => ide_exunit::Status::Passed,
            ResultStatus::Failed => ide_exunit::Status::Failed,
            ResultStatus::Invalid => ide_exunit::Status::Invalid(String::new()),
            ResultStatus::Skipped => ide_exunit::Status::Skipped(String::new()),
            ResultStatus::Excluded => ide_exunit::Status::Excluded(String::new()),
            ResultStatus::Interrupted => ide_exunit::Status::Interrupted,
            ResultStatus::NotRun => ide_exunit::Status::NotRun,
            ResultStatus::Unknown => ide_exunit::Status::Unknown(String::new()),
        },
        result: Some(result),
        console: None,
    };
    Some(Ok(Arc::new(failure::masked(FailureView::build(
        &model,
        &record,
        None,
        &ctx,
        &Limits::default(),
    )))))
}

fn view_from_job(
    job: &TestJob,
    module: &str,
    name: &str,
    record: u32,
    ctx: &FrameContext,
) -> Result<View, SharedString> {
    let Some(model) = job.model() else {
        return Err("The run did not start".into());
    };
    let rec = model
        .tests()
        .get(record as usize)
        .filter(|t| t.key.module == module && t.key.name == name)
        .or_else(|| {
            model
                .tests()
                .iter()
                .find(|t| t.key.module == module && t.key.name == name)
        });
    let Some(rec) = rec else {
        return Err("The run has no result for this test".into());
    };
    let console = job.run().map(|r| r.console(0));
    Ok(Arc::new(failure::masked(FailureView::build(
        model,
        rec,
        console,
        ctx,
        &Limits::default(),
    ))))
}

/// The probe's `Mix.Project.build_path()` (for `mix_env`), when it is not the default
/// `<root>/_build/<env>`: (base, per environment).
fn custom_build_path(probed: &Path, mix_env: &str, root: &Path) -> Option<(PathBuf, bool)> {
    if probed.file_name().and_then(|n| n.to_str()) == Some(mix_env) {
        let base = probed.parent()?;
        (base != root.join("_build")).then(|| (base.to_owned(), true))
    } else {
        Some((probed.to_owned(), false))
    }
}

fn stale_settings(s: &crate::settings::Settings) -> StaleSettings {
    StaleSettings {
        enabled: s.stale_on_save,
        ..StaleSettings::default()
    }
}

/// `mix test <args>` as the user would type it in the run's directory (the core's
/// quoting, so the dock, the tooltips and the cockpit show the same text).
pub fn display_command(r: &RunRequest) -> String {
    TargetCommand {
        target: Target::Suite,
        request: r.clone(),
        app: None,
        note: None,
    }
    .display()
}

/// Whether `target` can run under the debugger: its command names its test files (the
/// debug run waits for them to compile before the first test, ADR 0611), so not the whole
/// suite or an umbrella app.
pub fn debuggable(target: Target) -> bool {
    !matches!(target, Target::Suite | Target::App(_))
}

/// Whether `path` is an ExUnit test file (`*_test.exs`).
pub fn is_test_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with("_test.exs"))
}

/// How long ago, for the dock ("12.3 s").
pub fn fmt_duration(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else if ms < 60_000.0 {
        format!("{:.1} s", ms / 1000.0)
    } else {
        format!(
            "{}m {:02}s",
            (ms / 60_000.0) as u64,
            ((ms / 1000.0) as u64) % 60
        )
    }
}

/// The catalog's ids of `paths` (files it does not know are left out).
fn file_ids(c: &ide_exunit::Catalog, paths: &[PathBuf]) -> Vec<ide_exunit::FileId> {
    paths.iter().filter_map(|p| c.file_id(p)).collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ide_exunit::RunRequest;

    use super::{display_command, is_test_file};

    #[test]
    fn commands_are_shown_as_typed() {
        let r = RunRequest::new("/p", ["test/a_test.exs:12", "--seed", "4"]);
        assert_eq!(display_command(&r), "mix test test/a_test.exs:12 --seed 4");
        let r = RunRequest::new("/p", ["test/a_test.exs", "--only", "test:test it works"]);
        let shown = display_command(&r);
        assert!(
            shown.starts_with("mix test test/a_test.exs --only "),
            "{shown}"
        );
        assert!(shown.contains("test:test it works"), "{shown}");
    }

    #[test]
    fn build_paths() {
        use super::custom_build_path;
        let root = Path::new("/p");
        assert_eq!(
            custom_build_path(Path::new("/p/_build/dev"), "dev", root),
            None
        );
        assert_eq!(
            custom_build_path(Path::new("/p/out/dev"), "dev", root),
            Some((Path::new("/p/out").to_owned(), true))
        );
        assert_eq!(
            custom_build_path(Path::new("/b"), "dev", root),
            Some((Path::new("/b").to_owned(), false))
        );
    }

    #[test]
    fn test_files() {
        assert!(is_test_file(Path::new("/p/test/a_test.exs")));
        assert!(!is_test_file(Path::new("/p/test/test_helper.exs")));
        assert!(!is_test_file(Path::new("/p/lib/a.ex")));
    }
}
