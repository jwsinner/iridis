//! The workspace's tests and Mix jobs (Phase D GUI, C-05 steps 3–5; ADRs 0270–0275):
//! routing between [`TestsService`] and the views (TESTS navigator, gutter markers, RUN
//! dock, TEST RESULTS), the editors (saves, typing pauses, gutter clicks, the cursor) and
//! the project services (application model, trust, toolchain, formatter), plus the test
//! and Mix commands.
//!
//! Every Mix command goes through the C-05 queue (`queue.submit` for Mix tasks, `reserve`
//! for test runs inside `ide_exunit::TestJob`), with `Origin::User`, the project's build
//! path when it is custom, and the umbrella child's directory when the active file is in
//! one. Unsaved files are offered to be saved first. Untrusted folders get the reason
//! instead of a run.

use crate::design::TypeScale as _;
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::*;
use ide_exunit::Target;
use ide_fs::watch::FsBatch;
use ide_mix::jobs::{JobKind, JobRequest, Origin};

use super::Workspace;
use super::lsp_ui::Bottom;
use crate::exunit_ui::dock::{DockEvent, ResultsEvent, ResultsPanel, RunDock, mix_command};
use crate::exunit_ui::nav::{NavEvent, TestsNav};
use crate::exunit_ui::{TestsEvent, TestsService, gutter, is_test_file, shared};
use crate::services::job_queue;

/// The tests views and their subscriptions.
pub(super) struct TestsUi {
    pub service: Entity<TestsService>,
    pub nav: Entity<TestsNav>,
    pub dock: Entity<RunDock>,
    pub results: Entity<ResultsPanel>,
    /// The gutter markers of open test files wait for the next frame.
    gutter_pending: bool,
    /// The Run Task dialog's input.
    task_input: Option<(Entity<InputState>, Subscription)>,
    /// The `s2f.test` perf driver ran (`IRIDIS_PERF_S2F`).
    s2f_driven: bool,
    s2f_retry: bool,
    /// When the driver first looked (it waits for Expert at most a minute).
    s2f_since: Option<std::time::Instant>,
    /// Saves so far: the source version recorded with each Mix job (C-05 step 3).
    pub(super) saves: u64,
    /// A run was in progress at the last change (its end gives memory back, ADR 0625).
    was_running: bool,
    /// A run asked for while the toolchain or the IDE's ExUnit formatter was still being
    /// prepared (ADR 1002): the folder, the target and its title. It starts once runs can.
    queued: Option<(PathBuf, Target, SharedString)>,
    _subs: Vec<Subscription>,
}

impl TestsUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let service = cx.new(TestsService::new);
        let shared = service.read(cx).shared();
        let nav = cx.new(|cx| TestsNav::new(shared, cx));
        let dock = cx.new(|cx| RunDock::new(service.clone(), cx));
        let results = cx.new(|cx| ResultsPanel::new(service.clone(), cx));
        let subs = vec![
            cx.subscribe_in(&service, window, |this, _, ev: &TestsEvent, window, cx| {
                this.tests_event(ev, window, cx)
            }),
            cx.subscribe_in(
                &nav,
                window,
                |this, _, ev: &NavEvent, window, cx| match ev {
                    NavEvent::Open(path, line) => {
                        this.open_file(path.clone(), Some(line.saturating_sub(1)), window, cx)
                    }
                    NavEvent::Run(target, title) => {
                        this.run_tests(*target, title.clone(), window, cx)
                    }
                    NavEvent::Debug(target, title) => {
                        this.debug_tests(*target, title.clone(), window, cx)
                    }
                    NavEvent::Select(node) => {
                        let node = *node;
                        this.tests_ui.results.update(cx, |r, cx| r.show(node, cx));
                        this.lsp_ui.bottom = Some(Bottom::Results);
                        cx.notify();
                    }
                    NavEvent::RerunFailed => {
                        this.run_tests(Target::FailedOnly, "Rerun all failed".into(), window, cx)
                    }
                    NavEvent::Stop => this.stop_tests(cx),
                    NavEvent::SetStale(on) => {
                        let on = *on;
                        this.tests_ui
                            .service
                            .update(cx, |t, cx| t.set_stale_enabled(on, cx));
                    }
                },
            ),
            cx.subscribe_in(
                &dock,
                window,
                |this, _, ev: &DockEvent, window, cx| match ev {
                    DockEvent::Notice(msg) => {
                        this.status.update(cx, |s, cx| s.notice(msg.clone(), cx))
                    }
                    DockEvent::CancelWarmUp => this.warm_cancel(cx),
                    DockEvent::Link(text, l) => this.open_link(text.clone(), l.clone(), window, cx),
                    DockEvent::Suspect(model, id) => {
                        this.suspect_entry(model.clone(), *id, window, cx)
                    }
                },
            ),
            cx.subscribe_in(
                &results,
                window,
                |this, _, ev: &ResultsEvent, window, cx| match ev {
                    ResultsEvent::Open(path, line) => {
                        this.open_file(path.clone(), Some(line.saturating_sub(1)), window, cx)
                    }
                    ResultsEvent::Rerun(cmd, title) => {
                        let (cmd, title) = (cmd.clone(), title.clone());
                        this.with_saved(window, cx, move |this, _, cx| {
                            // After the save: the test's line as it is now (JB-29); by
                            // name in a file left unsaved (ADR 1160).
                            let unsaved = this.tests_unsaved(cx);
                            let r = this.tests_ui.service.update(cx, |t, cx| {
                                let cmd = t.relocate(&cmd, &unsaved)?;
                                t.run_request(cmd.request, title, cx)
                            });
                            if let Err(why) = r {
                                this.status.update(cx, |s, cx| s.notice(why, cx));
                            }
                        });
                    }
                    ResultsEvent::RerunFailed => {
                        this.run_tests(Target::FailedOnly, "Rerun all failed".into(), window, cx)
                    }
                    ResultsEvent::Notice(msg) => {
                        this.status.update(cx, |s, cx| s.notice(msg.clone(), cx))
                    }
                    ResultsEvent::Suspect(v) => this.suspect_failure(v.clone(), window, cx),
                    ResultsEvent::Readable(text, title) => this.open_readable(
                        text.to_string(),
                        SharedString::from(*title),
                        false,
                        window,
                        cx,
                    ),
                },
            ),
        ];
        Self {
            service,
            nav,
            dock,
            results,
            gutter_pending: false,
            task_input: None,
            s2f_driven: false,
            s2f_retry: false,
            s2f_since: None,
            saves: 0,
            was_running: false,
            queued: None,
            _subs: subs,
        }
    }
}

impl Workspace {
    fn tests_event(&mut self, ev: &TestsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TestsEvent::Changed { structure } => {
                let structure = *structure;
                if !self.ttw.tests_ready && self.tests_ui.service.read(cx).is_ready() {
                    self.ttw.tests_ready = true;
                    self.maybe_ttw_s2(cx);
                }
                self.tests_ui
                    .nav
                    .update(cx, |n, cx| n.refresh(structure, cx));
                self.sync_tests_state(cx);
                self.debug_tests_changed(cx);
                // A run's output, events and results are parsed on background threads:
                // once it ends, give the free pages back (ADR 0625).
                let running = self.tests_ui.service.read(cx).active_run().is_some();
                if std::mem::replace(&mut self.tests_ui.was_running, running) && !running {
                    crate::memory::release_soon(cx);
                }
                // Event → frame latency (the frame after this handler shows the change).
                if let Some(t) = self.tests_ui.service.read(cx).take_undrawn() {
                    window.on_next_frame(move |_, _| shared::record_latency(t.elapsed()));
                }
                let shown = self
                    .tests_ui
                    .service
                    .update(cx, |t, _| t.take_shown_pending());
                if shown {
                    let service = self.tests_ui.service.downgrade();
                    window.on_next_frame(move |_, cx| {
                        service.update(cx, |t, cx| t.result_drawn(cx)).ok();
                    });
                }
                self.schedule_gutter(window, cx);
                self.maybe_drive_s2f(window, cx);
            }
            TestsEvent::RunRequested => {
                self.lint_test_run_requested(cx);
                self.lsp_ui.bottom = Some(Bottom::Run);
                cx.notify();
            }
        }
    }

    /// Perf (`IRIDIS_PERF_S2F`, ADR 0275): once the restored file is visible, the test tree
    /// discovered, runs possible and Expert settled, insert a line break at the top of the
    /// active file and save it; the stale run that follows ends the scenario at
    /// `save.test_result_shown`. `IRIDIS_PERF_S2F=run-all` runs the whole suite instead.
    fn maybe_drive_s2f(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !crate::perf::s2f_driver() || self.tests_ui.s2f_driven {
            return;
        }
        let t = self.tests_ui.service.read(cx);
        // Steady state, as when the user saves while working: Expert has settled (ready,
        // failed or off) rather than compiling the project next to the test run; at most
        // a minute's wait for it.
        let since = *self
            .tests_ui
            .s2f_since
            .get_or_insert_with(std::time::Instant::now);
        let expert_settled = {
            use crate::lsp::ExpertState as E;
            let client = self.services.read(cx).client();
            let c = client.borrow();
            matches!(
                c.state(),
                E::Ready | E::Failed(_) | E::Off(_) | E::NeedsConsent
            ) || matches!(
                c.state(),
                E::Crashed {
                    restart_in: None,
                    ..
                }
            )
        } || since.elapsed() > std::time::Duration::from_secs(60);
        if !self.ttw.s1_marked
            || !t.is_ready()
            || t.blocked().is_some()
            || self.editors.read(cx).active().is_none()
            || !expert_settled
        {
            // Not yet: look again shortly (the last condition may change without an event).
            if !self.tests_ui.s2f_retry {
                self.tests_ui.s2f_retry = true;
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(100))
                        .await;
                    this.update_in(cx, |this, window, cx| {
                        this.tests_ui.s2f_retry = false;
                        this.maybe_drive_s2f(window, cx)
                    })
                    .ok();
                })
                .detach();
            }
            return;
        }
        self.tests_ui.s2f_driven = true;
        if crate::perf::s2f_run_all() {
            log::info!("perf: s2f driver: running the whole suite");
            // As a user watching the run would: the TESTS view is drawn while results stream.
            self.nav_visible = true;
            self.nav_tab = super::NavTab::Tests;
            self.run_tests(Target::Suite, "Run all tests".into(), window, cx);
            return;
        }
        log::info!("perf: s2f driver: editing and saving the active file");
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(300))
                .await;
            this.update_in(cx, |this, window, cx| {
                this.editors.update(cx, |e, cx| e.focus_active(window, cx));
            })
            .ok();
            // Outside the workspace's update: dispatching may draw the window.
            cx.update(|window, cx| {
                window.dispatch_keystroke(Keystroke::parse("enter").expect("key"), cx);
            })
            .ok();
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            this.update_in(cx, |this, window, cx| {
                this.editors.update(cx, |e, cx| e.save_active(window, cx))
            })
            .ok();
        })
        .detach();
    }

    /// The navigator's run availability, the stale setting, the status bar's test item.
    pub(super) fn sync_tests_state(&mut self, cx: &mut Context<Self>) {
        let t = self.tests_ui.service.read(cx);
        let (trusted, blocked, stale, ready) =
            (t.trusted(), t.blocked(), t.stale_enabled(), t.is_ready());
        let status = t.status_text();
        self.tests_ui
            .nav
            .update(cx, |n, cx| n.set_state(trusted, blocked, stale, ready, cx));
        self.status.update(cx, |s, cx| s.set_tests(status, cx));
    }

    /// Updates the gutter markers of the open test files at the next frame (once per
    /// frame however many changes arrive).
    fn schedule_gutter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tests_ui.gutter_pending {
            return;
        }
        self.tests_ui.gutter_pending = true;
        let weak = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            weak.update(cx, |this, cx| {
                this.tests_ui.gutter_pending = false;
                this.update_gutters(cx);
            })
            .ok();
        });
    }

    /// The gutter markers of every open test file, from the catalog.
    pub(super) fn update_gutters(&mut self, cx: &mut Context<Self>) {
        let tabs = self.editors.read(cx).test_tabs();
        if tabs.is_empty() {
            return;
        }
        let shared = self.tests_ui.service.read(cx).shared();
        let mut per_file = Vec::with_capacity(tabs.len());
        {
            let s = shared::lock(&shared);
            let mut agg = Vec::new();
            gutter::aggregate(&s.catalog, &mut agg);
            for p in tabs {
                let mut marks = Vec::new();
                gutter::marks_for(&s.catalog, &agg, &p, &mut marks);
                per_file.push((p, marks));
            }
        }
        self.editors.update(cx, |e, cx| {
            for (p, m) in &per_file {
                e.set_test_marks(p, m, cx);
            }
        });
    }

    /// The model, trust and toolchain changed: tell the tests service.
    pub(super) fn tests_services_changed(&mut self, cx: &mut Context<Self>) {
        let services = self.services.read(cx);
        let trusted = services.trusted();
        let (ctx, why) = match services.test_context() {
            Ok(c) => (Some(c), SharedString::default()),
            Err(why) => (None, why),
        };
        self.tests_ui
            .service
            .update(cx, |t, cx| t.set_runnable(trusted, ctx, why, cx));
        self.tests_run_queued(cx);
        self.sync_tests_state(cx);
        if crate::perf::s2f_driver() && self.tests_ui.service.read(cx).blocked().is_none() {
            self.tests_ui
                .service
                .update(cx, |t, _| t.enable_stale_for_perf());
        }
    }

    /// The application model changed.
    pub(super) fn tests_model(
        &mut self,
        model: &ide_mix::project::ProjectModel,
        cx: &mut Context<Self>,
    ) {
        self.tests_ui
            .service
            .update(cx, |t, cx| t.set_model(model, cx));
    }

    /// The folder closed or changed; `root`: the folder now open (its tests are discovered
    /// at once).
    pub(super) fn tests_open(
        &mut self,
        root: PathBuf,
        prefetched: Option<std::sync::mpsc::Receiver<crate::exunit_ui::Discovered>>,
        cx: &mut Context<Self>,
    ) {
        self.tests_ui.service.update(cx, |t, cx| {
            t.clear(cx);
            t.open(root, prefetched, cx)
        });
        // The prefetched tree is usually applied synchronously: `ttw.s2` need not wait for
        // the event round trip.
        if self.tests_ui.service.read(cx).is_ready() {
            self.ttw.tests_ready = true;
            self.maybe_ttw_s2(cx);
        }
        self.tests_ui.dock.update(cx, |d, cx| d.clear(cx));
        self.tests_ui.results.update(cx, |r, cx| r.clear(cx));
    }

    /// A file was saved in the editor.
    pub(super) fn tests_saved(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.tests_ui.saves += 1;
        let text = is_test_file(path)
            .then(|| self.editors.read(cx).text_of(path))
            .flatten();
        self.tests_ui
            .service
            .update(cx, |t, cx| t.saved(path, text, cx));
    }

    /// An open test file's text after a typing pause.
    pub(super) fn tests_edited(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(text) = self.editors.read(cx).text_of(&path) {
            self.tests_ui
                .service
                .update(cx, |t, cx| t.rediscover(path, text, cx));
        }
    }

    /// Files changed on disk: test files that are not open are re-discovered.
    pub(super) fn tests_disk_changed(&mut self, batch: &FsBatch, cx: &mut Context<Self>) {
        let open = self.editors.read(cx).test_tabs();
        let paths: Vec<PathBuf> = batch
            .changes
            .iter()
            .flat_map(|c| c.paths())
            .filter(|p| is_test_file(p) && !open.iter().any(|o| o == p))
            .map(std::path::Path::to_path_buf)
            .collect();
        let rescan = !batch.rescan.is_empty();
        self.tests_ui
            .service
            .update(cx, |t, cx| t.disk_changed(paths, rescan, cx));
    }

    /// A click on a gutter test marker.
    pub(super) fn gutter_run(
        &mut self,
        path: PathBuf,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shared = self.tests_ui.service.read(cx).shared();
        let node = {
            let s = shared::lock(&shared);
            gutter::node_on_row(&s.catalog, &path, row).map(|id| {
                let n = s.catalog.node(id);
                (id, s.catalog.str(n.label).to_owned(), n.kind)
            })
        };
        if let Some((id, label, kind)) = node {
            let what = match kind {
                ide_exunit::NodeKind::Module => "Run module",
                ide_exunit::NodeKind::Describe => "Run describe",
                _ => "Run test",
            };
            self.run_tests(
                Target::Node(id),
                format!("{what}: {label}").into(),
                window,
                cx,
            );
        }
    }

    /// Runs `target` (after offering to save unsaved files). A reason is shown when it
    /// cannot run (untrusted, no toolchain, nothing failed).
    pub(super) fn run_tests(
        &mut self,
        target: Target,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.needs_trust(cx) {
            return;
        }
        if let Some(why) = self.tests_ui.service.read(cx).blocked() {
            // Still preparing (the first seconds after a trusted open): the run waits for
            // it instead of being dropped (ADR 1002).
            if self.services.read(cx).tests_coming()
                && let Some(root) = self.root.clone()
            {
                self.with_saved(window, cx, move |this, _, cx| {
                    let msg = format!("{title}: starts once test runs are ready ({why})");
                    this.tests_ui.queued = Some((root, target, title));
                    this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                    this.tests_run_queued(cx);
                });
                return;
            }
            self.status.update(cx, |s, cx| s.notice(why, cx));
            return;
        }
        if let Err(why) = self.tests_ui.service.read(cx).command(target, &[]) {
            self.status.update(cx, |s, cx| s.notice(why, cx));
            return;
        }
        self.with_saved(window, cx, move |this, _, cx| {
            let unsaved = this.tests_unsaved(cx);
            let r = this
                .tests_ui
                .service
                .update(cx, |t, cx| t.run(target, title, &unsaved, cx));
            if let Err(why) = r {
                this.status.update(cx, |s, cx| s.notice(why, cx));
            }
        });
    }

    /// Starts the queued run once runs can start; drops it, saying why, when they no
    /// longer will (trust revoked, the toolchain not usable, the formatter failed) or the
    /// folder changed.
    fn tests_run_queued(&mut self, cx: &mut Context<Self>) {
        let Some((root, _, _)) = &self.tests_ui.queued else {
            return;
        };
        if self.root.as_deref() != Some(root.as_path()) {
            self.tests_ui.queued = None;
            return;
        }
        let blocked = self.tests_ui.service.read(cx).blocked();
        let why = match blocked {
            None => None,
            Some(_) if self.services.read(cx).tests_coming() => return,
            Some(why) => Some(why),
        };
        let Some((_, target, title)) = self.tests_ui.queued.take() else {
            return;
        };
        let r = match why {
            Some(why) => Err(why),
            None => {
                let unsaved = self.tests_unsaved(cx);
                self.tests_ui
                    .service
                    .update(cx, |t, cx| t.run(target, title.clone(), &unsaved, cx))
                    .map(drop)
            }
        };
        match r {
            Ok(()) => log::info!("tests: the queued run started: {title}"),
            Err(why) => {
                let msg = format!("{title}: not run: {why}");
                self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            }
        }
    }

    /// Test files whose unsaved text a run now leaves behind (Run Without Saving, or a
    /// queued run after more typing). Their editor text goes to the catalog first, so its
    /// tests and lines are the ones the user sees; the run selects them by name, because
    /// Mix runs the files as they are on disk (ADR 1160).
    pub(super) fn tests_unsaved(&mut self, cx: &mut Context<Self>) -> Vec<PathBuf> {
        let paths: Vec<PathBuf> = self.editors.update(cx, |e, _| {
            e.dirty_count();
            e.dirty_paths()
                .into_iter()
                .filter(|p| is_test_file(p))
                .collect()
        });
        for p in &paths {
            if let Some(text) = self.editors.read(cx).text_of(p) {
                let p = p.clone();
                self.tests_ui
                    .service
                    .update(cx, |t, cx| t.rediscover(p, text, cx));
            }
        }
        paths
    }

    /// The queued run's title, for the journey probe.
    pub(super) fn tests_queued(&self) -> Option<&str> {
        self.tests_ui.queued.as_ref().map(|(_, _, t)| t.as_ref())
    }

    /// Stops the newest test run that is not over.
    pub(super) fn stop_tests(&mut self, cx: &mut Context<Self>) {
        let active = self.tests_ui.service.read(cx).active_run();
        // A debug test run: detach first, then cancel (DBG-08).
        if active.is_some() && active == self.debug.test.job() && self.debug_tests_stop(cx) {
            return;
        }
        if active.is_none()
            && let Some((_, _, title)) = self.tests_ui.queued.take()
        {
            let msg = format!("{title}: cancelled before it started");
            self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            return;
        }
        match active {
            Some(id) => self.tests_ui.service.update(cx, |t, _| t.cancel(id)),
            None => self
                .status
                .update(cx, |s, cx| s.notice("No test run in progress".into(), cx)),
        }
    }

    /// Run Test at Cursor / Run Tests in Current File.
    pub(super) fn run_tests_here(
        &mut self,
        at_cursor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.needs_trust(cx) {
            return;
        }
        let Some((path, line)) = self.editors.read(cx).cursor_line(cx) else {
            self.status
                .update(cx, |s, cx| s.notice("Open a test file first".into(), cx));
            return;
        };
        let Some(file) = self.tests_ui.service.read(cx).file_id(&path) else {
            self.status.update(cx, |s, cx| {
                s.notice(
                    "Not a test file of this project (*_test.exs under an app's test paths)".into(),
                    cx,
                )
            });
            return;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if at_cursor {
            self.run_tests(
                Target::Line(file, line),
                format!("Run at {name}:{line}").into(),
                window,
                cx,
            );
        } else {
            self.run_tests(
                Target::File(file),
                format!("Run file {name}").into(),
                window,
                cx,
            );
        }
    }

    /// Runs `then` once unsaved files are dealt with: none, saved (Save All and Run), or
    /// left as they are (Run Without Saving).
    pub(super) fn with_saved(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (dirty, in_flight) = self.editors.update(cx, |e, _| e.unsaved_counts());
        if dirty == 0 {
            if in_flight == 0 {
                then(self, window, cx);
            } else {
                // `:w` or Ctrl+S, then a run key at once: the run waits for the save in
                // flight, so it reads the new text (VSC-01).
                self.save_all_then(window, cx, then);
            }
            return;
        }
        let msg = if dirty == 1 {
            "1 file has unsaved changes.".to_owned()
        } else {
            format!("{dirty} files have unsaved changes.")
        };
        let answer = window.prompt(
            PromptLevel::Info,
            &msg,
            Some("The run uses the files on disk. Save them first?"),
            &["Save All and Run", "Run Without Saving", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            this.update_in(cx, |this, window, cx| match choice {
                0 => this.save_all_then(window, cx, then),
                1 => then(this, window, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Saves every dirty tab off the UI thread (JB-12), then runs `then` once every file is
    /// on disk; a failure is reported and nothing runs.
    pub(super) fn save_all_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let saves = self.editors.update(cx, |e, cx| e.save_all(window, cx));
        cx.spawn_in(window, async move |this, cx| {
            let failed = saves.await;
            this.update_in(cx, |this, window, cx| {
                if failed.is_empty() {
                    then(this, window, cx);
                } else {
                    let msg = format!("Not run: could not save {}", failed.join(", "));
                    this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// A Mix job from the palette (C-05 step 3): through the queue, `Origin::User`.
    pub(super) fn run_mix(
        &mut self,
        kind: JobKind,
        args: Vec<String>,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_mix_with(kind, args, title, None, window, cx);
    }

    /// [`run_mix`](Self::run_mix) with a hook the queue runs right before the job starts.
    pub(super) fn run_mix_with(
        &mut self,
        kind: JobKind,
        args: Vec<String>,
        title: SharedString,
        hook: Option<ide_mix::jobs::StartHook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.needs_trust(cx) {
            return;
        }
        let ctx = self.services.read(cx).mix_context();
        let (token, toolchain) = match ctx {
            Ok(c) => c,
            Err(why) => {
                self.status.update(cx, |s, cx| s.notice(why, cx));
                return;
            }
        };
        let Some(root) = self.root.clone() else {
            return;
        };
        self.with_saved(window, cx, move |this, _, cx| {
            let mut req = JobRequest::new(kind.clone(), root.clone())
                .args(args.iter())
                .origin(Origin::User)
                .source_version(this.tests_ui.saves);
            if let Some(h) = hook {
                req = req.before_start(h);
            }
            let tests = this.tests_ui.service.read(cx);
            let env = if kind == JobKind::Test { "test" } else { "dev" };
            if let Some(bp) = tests.build_path_for(env) {
                req = req.build_path(bp);
            }
            let mut cwd = root.clone();
            let active = this.editors.read(cx).active().map(|t| t.path.clone());
            if let Some((app, dir)) = active.and_then(|p| tests.umbrella_app_of(&p)) {
                req = req.cwd(dir.clone()).app(app);
                cwd = dir;
            }
            let command: SharedString = mix_command(&kind, &args).into();
            match job_queue().submit(&token, &toolchain, req) {
                Ok(handle) => {
                    log::info!(
                        "mix: {} queued as {} (in {})",
                        command,
                        handle.id(),
                        cwd.display()
                    );
                    this.tests_ui
                        .dock
                        .update(cx, |d, cx| d.add_mix(handle, title, command, cwd, cx));
                    this.lsp_ui.bottom = Some(Bottom::Run);
                    cx.notify();
                }
                Err(e) => {
                    let msg = format!("{title}: {e}");
                    this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                }
            }
        });
    }

    /// "Mix: Run Task…": asks for the task and its arguments, then runs it.
    pub(super) fn ask_mix_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(why) = self.services.read(cx).mix_context() {
            self.status.update(cx, |s, cx| s.notice(why, cx));
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. ecto.migrate --step 1"));
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.submit_mix_task(window, cx);
            }
        });
        self.tests_ui.task_input = Some((input.clone(), sub));
        let weak = cx.entity().downgrade();
        let focus = input.clone();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let weak = weak.clone();
            dialog
                .title("Mix: Run Task")
                .w(px(480.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .child(div().text_color(muted).child(
                            "The task and its arguments, as after `mix` on the command line. \
                             It runs in the project's directory (or the umbrella app of the \
                             active file) through the job queue.",
                        ))
                        .child(Input::new(&input)),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("task-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("task-run").label("Run").primary().on_click(
                            move |_, window, cx| {
                                weak.update(cx, |this, cx| this.submit_mix_task(window, cx))
                                    .ok();
                            },
                        )),
                )
        });
        focus.update(cx, |s, cx| s.focus(window, cx));
    }

    fn submit_mix_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.tests_ui.task_input else {
            return;
        };
        let line = input.read(cx).value().trim().to_owned();
        let mut words = split_args(&line);
        if words.is_empty() {
            return;
        }
        window.close_dialog(cx);
        self.tests_ui.task_input = None;
        let task = words.remove(0);
        let task = task.strip_prefix("mix ").unwrap_or(&task).to_owned();
        let kind = match task.as_str() {
            "compile" => JobKind::Compile,
            "deps.get" => JobKind::DepsGet,
            "deps.compile" => JobKind::DepsCompile,
            "format" => JobKind::Format,
            "test" => JobKind::Test,
            _ => JobKind::Task(task.clone()),
        };
        let title = format!("mix {task}");
        self.run_mix(kind, words, title.into(), window, cx);
    }
}

/// Splits a command line into words: whitespace separates, double or single quotes group
/// (no escapes inside single quotes). Inside double quotes `\` escapes `"` and `\`;
/// outside, it escapes a quote or whitespace. Before anything else it is kept, so a Windows
/// path typed as it is (`priv\seeds.exs`, `C:\Users\me`, `\\server\share`) keeps its
/// backslashes (IEX-11, ADR 1146).
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut any = false;
    let mut quote: Option<char> = None;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => cur.push(c),
            (_, '\\') => {
                // In double quotes `\` escapes `"` and `\`; outside, quotes and whitespace.
                let escapes = |n: char| match quote {
                    Some(_) => n == '"' || n == '\\',
                    None => n == '"' || n == '\'' || n.is_whitespace(),
                };
                match it.peek() {
                    Some(&n) if escapes(n) => {
                        cur.push(n);
                        it.next();
                    }
                    _ => cur.push('\\'),
                }
                any = true;
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::split_args;

    #[test]
    fn task_lines_split_like_a_shell() {
        assert_eq!(
            split_args("ecto.migrate --step 1"),
            ["ecto.migrate", "--step", "1"]
        );
        assert_eq!(
            split_args(r#"run -e "IO.puts(:hi)" 'a b'"#),
            ["run", "-e", "IO.puts(:hi)", "a b"]
        );
        assert_eq!(split_args("  "), Vec::<String>::new());
        assert_eq!(split_args(r#"x """#), ["x", ""]);
    }

    /// IEX-11: a Windows path typed as it is keeps its backslashes (on main
    /// `priv\seeds.exs` became `privseeds.exs`); a backslash still escapes a quote or a
    /// space, and `\\` in double quotes (as the run form writes it) is one backslash.
    #[test]
    fn backslashes_are_kept_unless_they_escape() {
        assert_eq!(
            split_args(r"run priv\seeds.exs C:\Users\me\.iex.exs"),
            ["run", r"priv\seeds.exs", r"C:\Users\me\.iex.exs"]
        );
        assert_eq!(
            split_args(r#""C:\Program Files\x" a\ b \"q\" \\server\share 'c:\d' "\\""#),
            [
                r"C:\Program Files\x",
                "a b",
                "\"q\"",
                r"\\server\share",
                r"c:\d",
                "\\"
            ]
        );
        assert_eq!(split_args(r#""say \"hi\"""#), ["say \"hi\""]);
        assert_eq!(split_args(r"trailing\"), [r"trailing\"]);
    }
}
