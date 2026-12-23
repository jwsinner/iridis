//! The runtime workspace in the window (Phase E GUI; `crates/ide-runtime/README.md` GUI
//! checklist; ADRs 0340–0346): Run / Run Plain / Run in IEx, the CONSOLE tab, the RUNTIME
//! view in the editor area, runtime → source, and the `runtime.refresh.*` perf driver.
//!
//! Trust (G9): runs start only with the token and toolchain from
//! [`ProjectServices::mix_context`](crate::services::ProjectServices::mix_context), which an
//! untrusted folder does not have; the actions are disabled there with the trust prompt.
//! Changing folders or revoking trust stops the run.

use std::time::Duration;

use gpui_kit::*;

use super::lsp_ui::Bottom;
use super::{Aux, Workspace};
use crate::perf::{self, Phase};
use crate::runtime_ui::console::{ConsoleEvent, ConsoleView};
use crate::runtime_ui::view::{RuntimeView, RuntimeViewEvent};
use crate::runtime_ui::{RunKind, RuntimeEvent, RuntimeService};
use ide_runtime::helper::model::PidKey;

/// Where the perf driver is (ADR 0346).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Driver {
    #[default]
    Idle,
    Started,
    Full,
    Incremental,
    Stopping,
}

/// The workspace's runtime state.
pub(super) struct RuntimeUi {
    pub service: Entity<RuntimeService>,
    pub console: Entity<ConsoleView>,
    driver: Driver,
    /// The graph driver (E-06) started its Run.
    graph_driver: bool,
    _subs: Vec<Subscription>,
}

impl RuntimeUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> RuntimeUi {
        let service = cx.new(RuntimeService::new);
        let console = cx.new(|cx| ConsoleView::new(service.clone(), window, cx));
        let subs = vec![
            cx.observe(&service, |this, _, cx| {
                this.iterate_runtime_changed(cx);
                this.debug_sync_running(cx);
            }),
            cx.subscribe_in(
                &service,
                window,
                |this, _, ev: &RuntimeEvent, window, cx| this.runtime_event(ev, window, cx),
            ),
            cx.subscribe_in(
                &console,
                window,
                |this, _, ev: &ConsoleEvent, window, cx| match ev {
                    ConsoleEvent::ShowRuntime => this.show_runtime(window, cx),
                    ConsoleEvent::Open(t) => this.open_target(t, window, cx),
                    ConsoleEvent::Link(text, l) => {
                        this.open_link(text.clone(), l.clone(), window, cx)
                    }
                    ConsoleEvent::Notice(n) => {
                        this.status.update(cx, |s, cx| s.notice(n.clone(), cx))
                    }
                    ConsoleEvent::ShowProcess(name) => {
                        this.show_runtime(window, cx);
                        if let Some(Aux::Runtime { view, .. }) = &this.aux {
                            view.update(cx, |v, cx| v.show_process(name, window, cx));
                        }
                    }
                    ConsoleEvent::Debug => this.debug_app(window, cx),
                    ConsoleEvent::Suspect(id) => {
                        let model = this
                            .runtime
                            .console
                            .read(cx)
                            .readable()
                            .read(cx)
                            .model()
                            .clone();
                        this.suspect_entry(model, *id, window, cx)
                    }
                    ConsoleEvent::RecompileSuspect => this.suspect_recompile(false, window, cx),
                    ConsoleEvent::RecompileFix => this.suspect_recompile(true, window, cx),
                    ConsoleEvent::Recompile => {
                        let key = this
                            .runtime
                            .service
                            .read(cx)
                            .slot
                            .as_ref()
                            .map(|s| crate::iterate::SessionKey::Runtime(s.serial));
                        this.recompile(key, cx)
                    }
                },
            ),
        ];
        RuntimeUi {
            service,
            console,
            driver: Driver::Idle,
            graph_driver: false,
            _subs: subs,
        }
    }
}

impl Workspace {
    /// Run, Run Plain, Run in IEx (palette, RUNTIME view).
    pub(super) fn run_app(&mut self, kind: RunKind, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = self.services.read(cx).mix_context();
        let (token, toolchain) = match ctx {
            Ok(c) => c,
            Err(why) => {
                // The trust dialog (G9: nothing runs before the user trusts the folder).
                self.needs_trust(cx);
                self.status.update(cx, |s, cx| s.notice(why, cx));
                cx.notify();
                return;
            }
        };
        let Some(root) = self.root.clone() else {
            return;
        };
        self.runtime
            .service
            .update(cx, |s, cx| s.start(kind, root, token, toolchain, cx));
        self.lsp_ui.bottom = Some(Bottom::Console);
        if kind == RunKind::Iex {
            self.runtime
                .console
                .update(cx, |c, cx| c.focus_terminal(window, cx));
        }
        cx.notify();
    }

    /// The RUNTIME view in the editor area.
    pub(super) fn show_runtime(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Aux::Runtime { view, .. }) = &self.aux {
            let f = view.read(cx).focus_handle().clone();
            window.focus(&f, cx);
            return;
        }
        let (trusted, blocked) = self.runtime_runnable_state(cx);
        let service = self.runtime.service.clone();
        let view = cx.new(|cx| RuntimeView::new(service, trusted, blocked, window, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &RuntimeViewEvent, window, cx| match ev {
                RuntimeViewEvent::Close => this.close_aux(window, cx),
                RuntimeViewEvent::Run(kind) => this.run_app(*kind, window, cx),
                // The trust dialog says what trusting runs (ADR 0455).
                RuntimeViewEvent::Trust => this.open_trust_dialog(window, cx),
                RuntimeViewEvent::Source { module, function } => {
                    this.runtime_source(module.clone(), function.clone(), cx)
                }
                RuntimeViewEvent::ShowConsole => {
                    this.lsp_ui.bottom = Some(Bottom::Console);
                    cx.notify();
                }
                RuntimeViewEvent::Kill { pid, label } => this.runtime_kill(*pid, label.clone(), cx),
                RuntimeViewEvent::DriverEval(src) => {
                    if crate::runtime_ui::graph::driver::mode().is_some()
                        && let Some(grant) = this.services.read(cx).trust_token()
                    {
                        let src = src.clone();
                        this.runtime
                            .service
                            .update(cx, |s, cx| s.driver_eval(grant, src, cx));
                    }
                }
            },
        );
        let root = self.root.clone();
        view.update(cx, |v, cx| v.set_root(root, cx));
        let f = view.read(cx).focus_handle().clone();
        self.aux = Some(Aux::Runtime { view, _sub: sub });
        window.focus(&f, cx);
        cx.notify();
    }

    /// The graph driver: once the first look at the tree is in, the graph's scenario.
    fn graph_drive(
        &mut self,
        mode: crate::runtime_ui::graph::driver::Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let svc = self.runtime.service.clone();
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..600 {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let ready = svc.update(cx, |s, _| {
                    s.tree.tree.refreshes() > 0 && !s.tree.busy && !s.tree.rows.is_empty()
                });
                if ready {
                    break;
                }
            }
            this.update_in(cx, |this, window, cx| {
                // The graph gets the room the console had.
                this.lsp_ui.bottom = None;
                this.nav_visible = false;
                if let Some(Aux::Runtime { view, .. }) = &this.aux {
                    view.update(cx, |v, cx| v.drive_graph(mode, window, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// The graph's Kill (confirmed there): only with the folder's trust token (G9).
    fn runtime_kill(&mut self, pid: PidKey, label: SharedString, cx: &mut Context<Self>) {
        let Some(grant) = self.services.read(cx).trust_token() else {
            self.status.update(cx, |s, cx| {
                s.notice(
                    "This folder is not trusted: trust it to change its app".into(),
                    cx,
                )
            });
            return;
        };
        self.runtime
            .service
            .update(cx, |s, cx| s.kill(grant, pid, label, cx));
    }

    fn runtime_runnable_state(&self, cx: &App) -> (bool, Option<SharedString>) {
        let trusted = self.trust_ui.trusted;
        let blocked = if trusted {
            self.services.read(cx).mix_context().err()
        } else {
            None
        };
        (trusted, blocked)
    }

    /// Trust or the toolchain changed: the views' Run buttons, the perf driver.
    pub(super) fn runtime_runnable_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (trusted, blocked) = self.runtime_runnable_state(cx);
        if let Some(Aux::Runtime { view, .. }) = &self.aux {
            view.update(cx, |v, cx| v.set_runnable(trusted, blocked.clone(), cx));
        }
        self.maybe_drive_app(window, cx);
        self.debug_perf_start(window, cx);
        self.live_perf_start(window, cx);
        if crate::runtime_ui::graph::driver::mode().is_some()
            && !self.runtime.graph_driver
            && trusted
            && blocked.is_none()
        {
            log::info!("perf: graph driver: starting an instrumented Run");
            self.runtime.graph_driver = true;
            self.show_runtime(window, cx);
            self.run_app(RunKind::Run, window, cx);
        }
        if perf::runtime_driver()
            && self.runtime.driver == Driver::Idle
            && trusted
            && blocked.is_none()
        {
            log::info!("perf: runtime driver: starting an instrumented Run");
            self.runtime.driver = Driver::Started;
            self.show_runtime(window, cx);
            self.run_app(RunKind::Run, window, cx);
        }
    }

    /// A new folder, or trust revoked: the run stops (nothing of it may outlive the trust).
    pub(super) fn runtime_shutdown(&mut self, cx: &mut Context<Self>) {
        self.runtime.service.update(cx, |s, cx| s.shutdown(cx));
        if matches!(self.aux, Some(Aux::Runtime { .. })) {
            self.aux = None;
        }
    }

    fn runtime_source(
        &mut self,
        module: String,
        function: Option<(String, u8)>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let dirty = self.editors.read(cx).dirty_paths();
        self.runtime
            .service
            .update(cx, |s, cx| s.open_source(module, function, root, dirty, cx));
    }

    fn runtime_event(&mut self, ev: &RuntimeEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_runtime_event(ev, window, cx);
        if matches!(
            ev,
            RuntimeEvent::Attached(_) | RuntimeEvent::Ready | RuntimeEvent::Stopped
        ) {
            self.live_targets_changed(cx);
        }
        match ev {
            RuntimeEvent::Attached(_) => {}
            RuntimeEvent::Notice(msg) => {
                if !msg.is_empty() {
                    self.status.update(cx, |s, cx| s.notice(msg.clone(), cx));
                }
            }
            RuntimeEvent::Started => {
                // A debug run keeps the Debug panel up (its "Starting" state).
                let debug = self
                    .runtime
                    .service
                    .read(cx)
                    .slot
                    .as_ref()
                    .is_some_and(|s| s.debug);
                self.lsp_ui.bottom = Some(if debug {
                    Bottom::Debug
                } else {
                    Bottom::Console
                });
                self.iterate_runtime_started(cx);
                cx.notify();
            }
            RuntimeEvent::Open(req) => {
                let line = req.line.map(|l| l.saturating_sub(1));
                self.aux = None;
                if req.read_only {
                    self.editors.update(cx, |e, cx| {
                        e.open_read_only(req.path.clone(), line, window, cx)
                    });
                } else {
                    self.editors
                        .update(cx, |e, cx| e.open(req.path.clone(), line, window, cx));
                }
                let mut msg = String::new();
                if req.read_only {
                    msg.push_str("Toolchain source (read-only)");
                }
                if let Some(l) = &req.label {
                    if !msg.is_empty() {
                        msg.push_str(" · ");
                    }
                    msg.push_str(l);
                }
                if !msg.is_empty() {
                    self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                }
            }
            RuntimeEvent::Measured(span) => {
                // The models are applied (the end phase is marked). The outer callback runs
                // as the frame that draws them starts, the inner one as the next frame
                // request starts, after that frame was drawn and presented.
                let (end, drawn, started) = (span.end, span.drawn, span.started);
                log::info!(
                    "perf: {} ({:.1} ms from the refresh)",
                    end.name(),
                    started.elapsed().as_secs_f64() * 1e3
                );
                let weak = cx.entity().downgrade();
                window.on_next_frame(move |window, _| {
                    log::info!(
                        "perf: {}: frame start at {:.1} ms",
                        drawn.name(),
                        started.elapsed().as_secs_f64() * 1e3
                    );
                    window.on_next_frame(move |_, cx| {
                        log::info!(
                            "perf: {} ({:.1} ms from the refresh)",
                            drawn.name(),
                            started.elapsed().as_secs_f64() * 1e3
                        );
                        ide_perf::mark(drawn);
                        weak.update(cx, |this, cx| this.runtime_driver_step(end, cx))
                            .ok();
                    });
                });
                cx.notify();
            }
            RuntimeEvent::Ready => {
                self.iterate_runtime_ready(window, cx);
                if let Some(mode) = crate::runtime_ui::graph::driver::mode()
                    && self.runtime.graph_driver
                {
                    self.graph_drive(mode, window, cx);
                }
                if self.runtime.driver == Driver::Started {
                    // The project's application (its 10,000 workers) runs: the first,
                    // full refresh.
                    self.runtime.driver = Driver::Full;
                    perf::mark(Phase::RuntimeRefreshFullStart);
                    self.runtime.service.update(cx, |s, cx| {
                        s.refresh_measured(
                            Phase::RuntimeRefreshFullWorkers,
                            Phase::RuntimeRefreshFullEnd,
                            Phase::RuntimeRefreshFullDrawn,
                            cx,
                        )
                    });
                }
            }
            RuntimeEvent::Stopped => {
                if self.runtime.driver == Driver::Stopping {
                    perf::check_exit(Phase::RuntimeRefreshIncrementalDrawn, cx);
                }
            }
        }
    }

    fn runtime_driver_step(&mut self, ended: Phase, cx: &mut Context<Self>) {
        match (self.runtime.driver, ended) {
            (Driver::Full, Phase::RuntimeRefreshFullEnd) => {
                self.runtime.driver = Driver::Incremental;
                let svc = self.runtime.service.clone();
                cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    svc.update(cx, |s, cx| {
                        perf::mark(Phase::RuntimeRefreshIncrementalStart);
                        s.refresh_measured(
                            Phase::RuntimeRefreshIncrementalWorkers,
                            Phase::RuntimeRefreshIncrementalEnd,
                            Phase::RuntimeRefreshIncrementalDrawn,
                            cx,
                        )
                    });
                })
                .detach();
            }
            (Driver::Incremental, Phase::RuntimeRefreshIncrementalEnd) => {
                // Stop the run before quitting, so the scenario leaves nothing behind.
                self.runtime.driver = Driver::Stopping;
                self.runtime.service.update(cx, |s, cx| s.stop(cx));
            }
            _ => {}
        }
    }
}
