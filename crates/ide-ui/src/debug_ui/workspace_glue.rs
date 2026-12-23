//! The debugger's place in the workspace (DBG-10; ADRs 0551, 0552, 0555, 0556): the Debug
//! actions, starting a debug run (trust, OTP, `+D`), binding the run's DEBUG lane, the
//! gutter marks and inline values of open files, frame navigation, notifications, and the
//! Debug tab of the bottom dock.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::*;

use super::Workspace;
use super::lsp_ui::Bottom;
use crate::debug_ui::gutter::{self, Mark};
use crate::debug_ui::panel::DebugPanel;
use crate::debug_ui::perf::{self, Mode, Stage};
use crate::debug_ui::{
    DebugEvent, DebugService, FrameSource, RunningApp, Start, launch, process_label,
};
use crate::editor::DebugMark;
use crate::runtime_ui::{DebugAttach, Launch, NotDebuggable, RunKind, RuntimeEvent};

/// The workspace's debugger state.
pub(super) struct DebugUi {
    pub service: Entity<DebugService>,
    pub panel: Entity<DebugPanel>,
    /// Stop the run, then start it again as this kind with the debugger (the panel's
    /// Restart with Debugging; DBG-09, ADR 0913).
    restart: Option<RunKind>,
    /// Debug was asked while a Run was starting: attach when its helper connects (DBG-09).
    attach_pending: bool,
    /// The run whose "Debug attaches" hint was shown (once per run; DBG-09).
    hinted: Option<u64>,
    /// Debug test runs (DBG-08).
    pub(super) test: super::debug_test_flow::TestDebugState,
    _subs: Vec<Subscription>,
}

impl DebugUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> DebugUi {
        let service = cx.new(DebugService::new);
        let panel = cx.new(|cx| DebugPanel::new(service.clone(), window, cx));
        let subs =
            vec![
                cx.subscribe_in(&service, window, |this, _, ev: &DebugEvent, window, cx| {
                    this.debug_event(ev, window, cx)
                }),
            ];
        DebugUi {
            service,
            panel,
            restart: None,
            attach_pending: false,
            hinted: None,
            test: Default::default(),
            _subs: subs,
        }
    }
}

/// Converts the VM's Unix time (ns) of a hit into this process's monotonic clock.
fn instant_of_unix_ns(t: i64) -> Option<Instant> {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos() as i64;
    let ago = Duration::from_nanos(now_unix.checked_sub(t)?.max(0) as u64);
    Instant::now().checked_sub(ago)
}

impl Workspace {
    /// Startup: reads `debug.enable_on_launch` off the UI thread (DBG-09).
    pub(super) fn debug_launch_init(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            let on = cx
                .background_executor()
                .spawn(async move { crate::settings::Settings::load().debug.enable_on_launch })
                .await;
            this.update(cx, |this, cx| this.debug_set_on_launch(on, cx))
                .ok();
        });
        // Detached: `open_folder` drops `self.tasks` right after startup.
        task.detach();
    }

    fn debug_set_on_launch(&mut self, on: bool, cx: &mut Context<Self>) {
        ::log::info!(
            "debug: debugger on launch: {}",
            if on { "on" } else { "off" }
        );
        self.runtime
            .service
            .update(cx, |s, _| s.debug_on_launch = on);
        self.terminal
            .panel
            .update(cx, |p, _| p.debug_on_launch = on);
    }

    /// Toggle Debugger on Launch (persisted; DBG-09, ADR 0917): whether app VMs start with
    /// `+D`, so Debug attaches without a restart. Takes effect at the next launch.
    pub(super) fn debug_toggle_on_launch(&mut self, cx: &mut Context<Self>) {
        let on = !self.runtime.service.read(cx).debug_on_launch;
        self.debug_set_on_launch(on, cx);
        cx.background_executor()
            .spawn(
                async move { crate::settings::Settings::update(|s| s.debug.enable_on_launch = on) },
            )
            .detach();
        let running = self.runtime.service.read(cx).active();
        let msg = match (on, running) {
            (true, false) => "Debugger on launch: on (Debug attaches to a running app, OTP 29+)",
            (true, true) => {
                "Debugger on launch: on from the next launch (the app that runs keeps its flags)"
            }
            (false, false) => "Debugger on launch: off (Debug restarts a running app)",
            (false, true) => {
                "Debugger on launch: off from the next launch (the app that runs keeps its flags)"
            }
        };
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
    }

    /// A new folder (or none): the session and its breakpoints belong to the old one.
    pub(super) fn debug_folder_changed(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.debug.service.update(cx, |s, cx| s.set_root(root, cx));
        self.debug_trust_changed(cx);
    }

    /// The folder was trusted or its trust revoked: evaluation, watches, conditions and log
    /// points follow (G9; ADR 0573). A revoked grant also stops them by itself.
    pub(super) fn debug_trust_changed(&mut self, cx: &mut Context<Self>) {
        let token = self
            .root
            .as_ref()
            .and_then(|r| crate::trust::lock(&self.trust).get(r));
        self.debug
            .service
            .update(cx, |s, cx| s.set_trust(token, cx));
        self.live_trust_changed(cx);
    }

    /// The breakpoint editor's options and scope for `path`:`line` (DBG-05, DBG-07).
    pub(super) fn debug_breakpoint_options(
        &mut self,
        path: PathBuf,
        line: u32,
        module: Option<String>,
        (options, scope): (ide_debug::wire::BreakpointOptions, ide_debug::wire::Scope),
        cx: &mut Context<Self>,
    ) {
        if self.root.is_none() {
            return;
        }
        self.debug.service.update(cx, |s, cx| {
            s.apply_breakpoint_options(path, line, module, options, scope, cx)
        });
    }

    /// The Debug tab's badge (paused processes) and live dot (attached).
    pub(super) fn debug_tab_state(&self, cx: &App) -> (Option<SharedString>, bool) {
        let s = self.debug.service.read(cx);
        let n = s.snap.paused.len();
        (
            (n > 0).then(|| SharedString::from(n.to_string())),
            s.attached(),
        )
    }

    /// Shows the Debug panel.
    pub(super) fn show_debug(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lsp_ui.bottom = Some(Bottom::Debug);
        let f = self.debug.panel.read(cx).focus_handle().clone();
        window.focus(&f, cx);
        cx.notify();
    }

    /// Debug: the project's app (`mix phx.server` or `mix run --no-halt`) with `+D`, or the
    /// app that runs now, attached without a restart (DBG-09).
    pub(super) fn debug_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_start(None, RunKind::Run, window, cx);
    }

    /// Restart with Debugging, once the old run stopped: the same kind of run, with `+D`
    /// (DBG-09; ADR 0913).
    fn debug_restart(&mut self, kind: RunKind, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_start(None, kind, window, cx);
    }

    /// The app run the Debug view describes when the session is not bound to it (DBG-09):
    /// follows the runtime service (cheap: a few field reads per change).
    pub(super) fn debug_sync_running(&mut self, cx: &mut Context<Self>) {
        let running = {
            let r = self.runtime.service.read(cx);
            let command = r
                .slot
                .as_ref()
                .filter(|s| s.alive() && !s.debug)
                .map(|s| s.command.clone());
            command.and_then(|command| {
                let attach = match r.debug_attach() {
                    DebugAttach::Now(_) | DebugAttach::AtHelper(_) => Ok(()),
                    DebugAttach::Restart(why) => Err(why),
                    DebugAttach::NoRun | DebugAttach::Starting | DebugAttach::Bound => {
                        return None;
                    }
                };
                Some(RunningApp { command, attach })
            })
        };
        if self.debug.service.read(cx).running != running {
            self.debug
                .service
                .update(cx, |s, cx| s.set_running(running, cx));
        }
    }

    /// Debug on the app that runs now (DBG-09; ADR 0912): binds it without a restart when
    /// its VM has the engine, or says why not and offers Restart with Debugging. `false`
    /// when no app runs (Debug starts one).
    fn debug_attach_running(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let state = self.runtime.service.read(cx).debug_attach();
        match state {
            DebugAttach::NoRun => return false,
            DebugAttach::Bound => {}
            DebugAttach::Starting => {
                // A Run is compiling: the debugger attaches when its helper connects.
                self.debug.attach_pending = true;
                self.debug.service.update(cx, |s, cx| s.starting(cx));
            }
            DebugAttach::AtHelper(serial) => {
                // Bound at RuntimeEvent::Attached, like a Debug start.
                let _ = self
                    .runtime
                    .service
                    .update(cx, |s, _| s.attach_debugger(serial));
                self.debug.service.update(cx, |s, cx| s.starting(cx));
            }
            DebugAttach::Now(serial) => self.debug_bind_running(serial, cx),
            DebugAttach::Restart(NotDebuggable::Otp(found)) => {
                self.debug
                    .service
                    .update(cx, |s, cx| s.refused(Start::NeedsOtp(found), cx));
            }
            DebugAttach::Restart(why) => {
                self.debug
                    .service
                    .update(cx, |s, cx| s.refused(Start::RunningPlain(why), cx));
            }
        }
        self.show_debug(window, cx);
        true
    }

    /// Hands run `serial`'s DEBUG lane to the session: the debugger attaches to the
    /// running VM (no restart) and arms the breakpoints.
    fn debug_bind_running(&mut self, serial: u64, cx: &mut Context<Self>) {
        let t0 = Instant::now();
        let link = self
            .runtime
            .service
            .update(cx, |s, _| s.attach_debugger(serial));
        let msg: SharedString = match link {
            Some((client, lane)) => {
                self.debug
                    .service
                    .update(cx, |s, cx| s.bind_running(serial, client, lane, cx));
                ::log::info!(
                    "debug: attached to the running app (run {serial}) in {:?}",
                    t0.elapsed()
                );
                "Debugger attached to the running app (no restart)".into()
            }
            // The lane went to an earlier session of this run (or the helper is gone).
            None => "Could not attach the debugger: the run's connection is not available".into(),
        };
        self.status.update(cx, |s, cx| s.notice(msg, cx));
        self.debug_sync_running(cx);
    }

    /// Debug a run configuration's command (C-06) instead of the project's.
    pub(super) fn debug_config(
        &mut self,
        cfg: ide_mix::run_config::RunConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.debug_start(Some(cfg), RunKind::Run, window, cx);
    }

    fn debug_start(
        &mut self,
        cfg: Option<ide_mix::run_config::RunConfig>,
        kind: RunKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.lsp_ui.bottom = Some(Bottom::Debug);
        let ctx = self.services.read(cx).mix_context();
        let (token, toolchain) = match ctx {
            Ok(c) => c,
            Err(why) => {
                // G9: nothing runs before the user trusts the folder.
                let start = if !self.trust_ui.trusted {
                    self.needs_trust(cx);
                    Start::Untrusted
                } else {
                    Start::NoToolchain(why.to_string().trim_end_matches('.').to_owned())
                };
                self.debug.service.update(cx, |s, cx| s.refused(start, cx));
                self.status.update(cx, |s, cx| s.notice(why, cx));
                cx.notify();
                return;
            }
        };
        let otp = toolchain.versions.otp.as_ref();
        if let Err(found) = launch::otp_check(otp.map(|o| o.major), otp.map(|o| o.full.as_str())) {
            self.debug
                .service
                .update(cx, |s, cx| s.refused(Start::NeedsOtp(found), cx));
            self.status.update(cx, |s, cx| {
                s.notice("The debugger needs OTP 29 or later".into(), cx)
            });
            cx.notify();
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.debug.test.active() {
            // One debug session at a time: the test run's.
            self.show_debug(window, cx);
            self.status.update(cx, |s, cx| {
                s.notice("A test is being debugged: stop it first".into(), cx)
            });
            return;
        }
        // An app runs: attach to it, no restart (DBG-09).
        if self.debug_attach_running(window, cx) {
            return;
        }
        let custom = match cfg {
            None => None,
            Some(cfg) => {
                let secrets = self.terminal.panel.read(cx).secrets.clone();
                match ide_mix::run_config::command_spec(&cfg, &root, &toolchain, &secrets) {
                    Ok(spec) => {
                        let (args, text) = config_args(&cfg);
                        Some((spec, text, args))
                    }
                    Err(e) => {
                        self.status.update(cx, |s, cx| {
                            s.notice(format!("Could not debug `{}`: {e}", cfg.name).into(), cx)
                        });
                        return;
                    }
                }
            }
        };
        self.debug.service.update(cx, |s, cx| s.starting(cx));
        let launch = Launch {
            debug: true,
            custom,
        };
        self.runtime.service.update(cx, |s, cx| {
            s.start_with(kind, root, token, toolchain, launch, cx)
        });
        cx.notify();
    }

    /// F5: Continue the selected process, or Debug when nothing is paused and no debug run
    /// is going (VS Code's F5).
    pub(super) fn debug_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (paused, running) = {
            let s = self.debug.service.read(cx);
            (
                s.sel.is_some(),
                matches!(s.start, Start::Running(_) | Start::Starting),
            )
        };
        if paused {
            self.debug.service.update(cx, |s, cx| s.resume_selected(cx));
        } else if !running {
            // Starts the app, or attaches to the one that runs (DBG-09).
            self.debug_app(window, cx);
        }
    }

    /// Stop: ends the debug run's VM (Stop App).
    pub(super) fn debug_stop(&mut self, cx: &mut Context<Self>) {
        if self.debug_tests_stop(cx) {
            return;
        }
        let debugging = self
            .runtime
            .service
            .read(cx)
            .slot
            .as_ref()
            .is_some_and(|s| s.debug);
        if debugging {
            self.runtime.service.update(cx, |s, cx| s.stop(cx));
        }
    }

    /// F10/F11/Shift+F11 (⌘: F6/F7/F8): steps the selected process (DBG-04).
    pub(super) fn debug_step(&mut self, kind: ide_debug::wire::StepKind, cx: &mut Context<Self>) {
        use ide_debug::wire::StepKind;
        let what = match kind {
            StepKind::Over => "Step Over",
            StepKind::Into => "Step Into",
            StepKind::Out => "Step Out",
            StepKind::RunTo => "Run to Cursor",
        };
        if !self.debug_can(ide_debug::features::Feature::Step, cx) {
            self.debug_unsupported(what, ide_debug::features::Feature::Step, cx);
            return;
        }
        self.debug.service.update(cx, |s, cx| s.step(kind, cx));
    }

    /// Ctrl+F10 (⌃⌘C): runs the selected process to the cursor's line (DBG-04).
    pub(super) fn debug_run_to_cursor(&mut self, cx: &mut Context<Self>) {
        let f = ide_debug::features::Feature::RunToCursor;
        if !self.debug_can(f, cx) {
            self.debug_unsupported("Run to Cursor", f, cx);
            return;
        }
        let Some((path, line, module)) = self.editors.read(cx).breakpoint_at_cursor(cx) else {
            self.status.update(cx, |s, cx| {
                s.notice("Run to Cursor: put the cursor in an Elixir file".into(), cx)
            });
            return;
        };
        self.debug
            .service
            .update(cx, |s, cx| s.run_to(&path, line, module.as_deref(), cx));
    }

    /// Attached, a paused process selected, and the engine has `f`.
    fn debug_can(&self, f: ide_debug::features::Feature, cx: &App) -> bool {
        let s = self.debug.service.read(cx);
        s.attached() && s.selected().is_some() && s.has(f)
    }

    /// A debugger command the attached engine does not have (steps, pause, run to
    /// cursor): says so instead of doing nothing.
    pub(super) fn debug_unsupported(
        &mut self,
        what: &'static str,
        f: ide_debug::features::Feature,
        cx: &mut Context<Self>,
    ) {
        let s = self.debug.service.read(cx);
        let msg: SharedString = if !s.attached() {
            format!("{what}: not debugging").into()
        } else if s.stepping_selected().is_some() {
            format!("{what}: the selected process is still running its step").into()
        } else if s.selected().is_none() {
            format!("{what}: no paused process is selected").into()
        } else if !s.has(f) {
            format!("{what} is not supported by the attached debug engine yet").into()
        } else {
            return;
        };
        self.status.update(cx, |st, cx| st.notice(msg, cx));
    }

    /// F9: toggles the breakpoint on the cursor's line.
    pub(super) fn debug_toggle_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some((path, line, module)) = self.editors.read(cx).breakpoint_at_cursor(cx) else {
            return;
        };
        self.debug_breakpoint(path, line, module, cx);
    }

    /// A gutter click or F9.
    pub(super) fn debug_breakpoint(
        &mut self,
        path: PathBuf,
        line: u32,
        module: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.root.is_none() {
            return;
        }
        self.debug
            .service
            .update(cx, |s, cx| s.toggle_breakpoint(path, line, module, cx));
        self.debug_attach_hint(cx);
    }

    /// A breakpoint set while an app runs that the debugger is not attached to: once per
    /// run, the status bar says that Debug attaches to it as it runs (DBG-09; ADR 0912).
    fn debug_attach_hint(&mut self, cx: &mut Context<Self>) {
        let serial = match self.runtime.service.read(cx).debug_attach() {
            DebugAttach::Now(s) | DebugAttach::AtHelper(s) => s,
            _ => return,
        };
        if self.debug.hinted == Some(serial) || self.debug.service.read(cx).attached() {
            return;
        }
        self.debug.hinted = Some(serial);
        let msg = format!(
            "Breakpoint kept: Debug ({}) attaches to the running app, no restart",
            crate::actions::shortcut_label(crate::actions::debug_keys::CONTINUE)
        );
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
    }

    /// The runtime service's events the debugger follows.
    pub(super) fn debug_runtime_event(
        &mut self,
        ev: &RuntimeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            RuntimeEvent::Attached(serial) => {
                // Debug was asked while this Run was compiling (DBG-09).
                if std::mem::take(&mut self.debug.attach_pending) {
                    match self.runtime.service.read(cx).debug_attach() {
                        DebugAttach::Now(s) => {
                            let _ = self.runtime.service.update(cx, |r, _| {
                                r.slot
                                    .as_mut()
                                    .filter(|x| x.serial == s)
                                    .map(|x| x.debug = true)
                            });
                        }
                        DebugAttach::Restart(why) => {
                            let start = match why {
                                NotDebuggable::Otp(found) => Start::NeedsOtp(found),
                                why => Start::RunningPlain(why),
                            };
                            self.debug.service.update(cx, |s, cx| s.refused(start, cx));
                        }
                        _ => {}
                    }
                }
                let link = self
                    .runtime
                    .service
                    .update(cx, |s, _| s.take_debug_link(*serial));
                if let Some((client, lane)) = link {
                    self.debug
                        .service
                        .update(cx, |s, cx| s.bind(*serial, client, lane, cx));
                }
                self.debug_sync_running(cx);
            }
            // The app is up: its modules are on the code path now. Breakpoints the engine
            // refused while Mix was still starting the VM are sent again.
            RuntimeEvent::Ready => {
                let debugging = self
                    .runtime
                    .service
                    .read(cx)
                    .slot
                    .as_ref()
                    .is_some_and(|s| s.debug);
                if debugging {
                    self.debug.service.update(cx, |s, cx| s.modules_changed(cx));
                }
            }
            RuntimeEvent::Stopped => {
                let serial = self
                    .runtime
                    .service
                    .read(cx)
                    .slot
                    .as_ref()
                    .map(|s| s.serial);
                let test = self.debug.test.serial();
                self.debug.service.update(cx, |s, cx| {
                    // A debug test run's session ends with its test run, not the app's.
                    if let Some(serial) = serial.or(s.bound).filter(|x| Some(*x) != test) {
                        s.run_ended(serial, cx)
                    }
                });
                self.debug.attach_pending = false;
                if let Some(kind) = self.debug.restart.take() {
                    self.debug_restart(kind, window, cx);
                }
            }
            _ => {}
        }
    }

    fn debug_event(&mut self, ev: &DebugEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            DebugEvent::Stopped {
                handle,
                focus,
                t_hit_ns,
            } => {
                if crate::perf::debug_driver() || ide_perf::trace::is_enabled() {
                    let t_hit = t_hit_ns.and_then(instant_of_unix_ns);
                    if let Some(t) = t_hit {
                        ide_perf::mark_at(ide_perf::Phase::DebugHit, t);
                    }
                    perf::stop_seen(t_hit);
                    // Marked once the frame that shows the stop was drawn and presented.
                    let weak = cx.weak_entity();
                    let handle = *handle;
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |window, cx| {
                            perf::break_shown(t_hit, cx);
                            weak.update(cx, |this, cx| this.debug_perf_shown(handle, window, cx))
                                .ok();
                        });
                    });
                }
                if *focus {
                    self.lsp_ui.bottom = Some(Bottom::Debug);
                    let src = self.debug.service.read(cx).frame_source(0);
                    if let Some(src) = src {
                        self.debug_open(&src, window, cx);
                    }
                } else {
                    let msg = {
                        let s = self.debug.service.read(cx);
                        s.snap.paused(*handle).map(|p| {
                            let (label, _) = process_label(p);
                            let line = p.stop.paused.line.map(|l| format!(" at line {l}"));
                            SharedString::from(format!(
                                "{label} paused{} · {} paused",
                                line.unwrap_or_default(),
                                s.snap.paused.len()
                            ))
                        })
                    };
                    if let Some(m) = msg {
                        self.status.update(cx, |s, cx| s.notice(m, cx));
                    }
                }
                cx.notify();
            }
            DebugEvent::Marks => self.debug_push_marks(None, cx),
            DebugEvent::Notice(n) => self.status.update(cx, |s, cx| s.notice(n.clone(), cx)),
            DebugEvent::Open(src) => self.debug_open(src, window, cx),
            DebugEvent::Toolchain => self.open_toolchain(window, cx),
            DebugEvent::Start => self.debug_app(window, cx),
            DebugEvent::Trust => self.open_trust_dialog(window, cx),
            DebugEvent::DebugTestAgain => self.debug_tests_again(window, cx),
            DebugEvent::Restart => {
                // Restart with Debugging keeps the kind of run: IEx stays IEx (DBG-09).
                let kind = self.runtime.service.read(cx).slot.as_ref().map(|s| s.kind);
                let kind = match kind {
                    Some(RunKind::Iex) => RunKind::Iex,
                    _ => RunKind::Run,
                };
                if self.runtime.service.read(cx).active() {
                    self.debug.restart = Some(kind);
                    self.runtime.service.update(cx, |s, cx| s.stop(cx));
                } else {
                    self.debug_restart(kind, window, cx);
                }
            }
        }
    }

    /// Opens a frame's source: project files writable, dependency and toolchain files
    /// read-only (C-06/E-04), the E-04 source link when the file is not on this machine.
    fn debug_open(&mut self, src: &FrameSource, window: &mut Window, cx: &mut Context<Self>) {
        let line0 = src.line.map(|l| l.saturating_sub(1));
        match &src.file {
            Some(f) if f.is_file() => {
                let project = self.root.as_ref().is_some_and(|r| {
                    f.starts_with(r)
                        && !f.starts_with(r.join("deps"))
                        && !f.starts_with(r.join("_build"))
                });
                self.aux = None;
                let f = f.clone();
                if project {
                    self.editors
                        .update(cx, |e, cx| e.open(f, line0, window, cx));
                } else {
                    self.editors
                        .update(cx, |e, cx| e.open_read_only(f.clone(), line0, window, cx));
                    let name = f
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.status.update(cx, |s, cx| {
                        s.notice(format!("Library source `{name}` (read-only)").into(), cx)
                    });
                }
            }
            _ if !src.module.is_empty() => {
                let Some(root) = self.root.clone() else {
                    return;
                };
                let dirty = self.editors.read(cx).dirty_paths();
                let (m, f) = (src.module.clone(), src.function.clone());
                self.runtime
                    .service
                    .update(cx, |s, cx| s.open_source(m, f, root, dirty, cx));
            }
            _ => {}
        }
        self.debug_push_marks(None, cx);
    }

    /// The gutter marks (and inline values) of every open file, or of `only`.
    pub(super) fn debug_push_marks(
        &mut self,
        only: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        let (snap, exec, vars, features, labels, sel) = {
            let s = self.debug.service.read(cx);
            let labels: Vec<(ide_debug::wire::ProcId, String)> = s
                .snap
                .paused
                .iter()
                .map(|p| (p.handle.pid, process_label(p).0))
                .collect();
            let (vars, stages) = if s.frame == 0 {
                (s.top_vars(), s.top_stages())
            } else {
                (Vec::new(), Vec::new())
            };
            (
                s.snap.clone(),
                s.execution(),
                (vars, stages),
                s.snap.features,
                labels,
                s.sel,
            )
        };
        let paths = self.editors.read(cx).open_paths();
        let mut all: Vec<(PathBuf, Vec<DebugMark>)> = Vec::new();
        for path in paths {
            if only.is_some_and(|o| o != path) {
                continue;
            }
            let at = exec.as_ref().filter(|(f, _)| *f == path).map(|(_, l)| *l);
            let marks = gutter::marks_for(&snap, &path, at, sel)
                .into_iter()
                .map(|(row, m)| {
                    let line = row as u32 + 1;
                    let tip: SharedString = match m {
                        Mark::Execution => "The selected process is paused here".into(),
                        Mark::ExecutionAtBreakpoint => format!(
                            "The selected process is paused here. {}",
                            gutter::tooltip(&snap, &path, line).unwrap_or_default()
                        )
                        .into(),
                        Mark::OtherProcess => {
                            let who: Vec<&str> = snap
                                .paused
                                .iter()
                                .filter(|p| {
                                    p.stop.paused.line == Some(line)
                                        && gutter::stop_file(&snap, p).is_some_and(|f| f == path)
                                })
                                .filter_map(|p| {
                                    labels
                                        .iter()
                                        .find(|(pid, _)| *pid == p.handle.pid)
                                        .map(|(_, l)| l.as_str())
                                })
                                .collect();
                            format!("Paused here: {}", who.join(", ")).into()
                        }
                        Mark::MovedHere => "A breakpoint above moved to this line".into(),
                        _ => gutter::tooltip(&snap, &path, line)
                            .unwrap_or_default()
                            .into(),
                    };
                    (row, m, tip)
                })
                .collect();
            all.push((path, marks));
        }
        let (editing, gate) = {
            let s = self.debug.service.read(cx);
            (s.editing(), s.snap.evaluation)
        };
        // The breakpoint editor's "This Process" (DBG-07).
        let selected = sel
            .and_then(|h| snap.paused.iter().find(|p| p.handle.pid == h.pid))
            .map(|p| (p.handle.pid, SharedString::from(process_label(p).0)));
        self.editors.update(cx, |e, cx| {
            e.set_debug_features(features);
            e.set_debug_editing(editing, gate);
            e.set_debug_process(selected, &labels);
            for (path, marks) in all {
                e.set_debug_marks(&path, marks, cx);
            }
            match &exec {
                Some((f, l)) if !vars.0.is_empty() || !vars.1.is_empty() => {
                    e.set_inline_values(Some((f, *l, &vars.0, &vars.1)), cx)
                }
                _ => e.set_inline_values(None, cx),
            }
        });
    }
}

/// The `IRIDIS_PERF_DEBUG` driver (ADR 0557; [`perf`]).
impl Workspace {
    /// Starts the driver once the folder is trusted, its toolchain usable and the first
    /// frame shown: sets the breakpoint, then Debug.
    pub(super) fn debug_perf_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if perf::mode().is_none() || perf::stage() != Stage::Idle {
            return;
        }
        let ready = self.services.read(cx).mix_context().is_ok() && self.ttw.s1_marked;
        let Some(root) = self.root.clone().filter(|_| ready) else {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                this.update_in(cx, |this, window, cx| this.debug_perf_start(window, cx))
                    .ok();
            })
            .detach();
            return;
        };
        let (rel, line) = perf::breakpoint();
        let file = root.join(&rel);
        let module = std::fs::read_to_string(&file).ok().and_then(|text| {
            let p = ide_index::ParsedFile::new(text.clone());
            ide_debug::locate::module_at_line(text.as_bytes(), p.symbols(), line)
        });
        let Some(module) = module else {
            log::warn!("perf: debug driver: no module at {}:{line}", file.display());
            perf::set_stage(Stage::Done);
            return;
        };
        perf::set_stage(Stage::Starting);
        if root.join("deps").is_dir() {
            self.debug_perf_begin(file, line, module, window, cx);
            return;
        }
        // A fresh fixture copy: `mix deps.get` first (offline in perf runs: HEX_OFFLINE=1).
        log::info!("perf: debug driver: `mix deps.get` first (no deps/)");
        let Ok((token, toolchain)) = self.services.read(cx).mix_context() else {
            return;
        };
        let task = cx.background_spawn(async move {
            let req = ide_mix::jobs::JobRequest::new(ide_mix::jobs::JobKind::DepsGet, &root)
                .origin(ide_mix::jobs::Origin::User);
            crate::services::job_queue()
                .submit(&token, &toolchain, req)
                .ok()
                .and_then(|h| h.wait(Duration::from_secs(600)))
                .is_some()
        });
        cx.spawn_in(window, async move |this, cx| {
            let ok = task.await;
            log::info!("perf: debug driver: deps.get done ({ok})");
            this.update_in(cx, |this, window, cx| {
                this.debug_perf_begin(file, line, module, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn debug_perf_begin(
        &mut self,
        file: PathBuf,
        line: u32,
        module: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!(
            "perf: debug driver: breakpoint at {}:{line} ({module}); Debug",
            file.display()
        );
        let scope = perf::scope().and_then(|(name, pattern)| {
            Some(ide_debug::wire::Scope::Message {
                target: ide_debug::wire::MessageTarget::Name(
                    crate::debug_ui::scope::atom_text(&name)?.into(),
                ),
                pattern: pattern.into(),
            })
        });
        self.debug.service.update(cx, |s, cx| {
            match scope {
                Some(scope) => s.apply_breakpoint_options(
                    file.clone(),
                    line,
                    Some(module),
                    ide_debug::wire::BreakpointOptions::default(),
                    scope,
                    cx,
                ),
                None => s.toggle_breakpoint(file.clone(), line, Some(module), cx),
            }
            if perf::break_on_raise() {
                s.toggle_break_on_raise(cx);
            }
        });
        self.debug_app(window, cx);
        self.debug_perf_poll(file, line, false, window, cx);
    }

    /// Waits until the breakpoint is armed in the VM, then sends the first request (from a
    /// thread: it returns when the process is resumed). A breakpoint pending on a module
    /// the VM has not loaded yet gets one warm-up request, which loads it.
    fn debug_perf_poll(
        &mut self,
        file: PathBuf,
        line: u32,
        warmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if perf::stage() != Stage::Starting {
            return;
        }
        let state = {
            let s = self.debug.service.read(cx);
            s.snap
                .breakpoint_at(&file, line)
                .filter(|_| s.attached())
                .map(|b| b.state.clone())
        };
        let port = perf::port();
        if state.as_ref().is_some_and(|b| b.is_armed()) {
            log::info!("perf: debug driver: armed; GET {}", perf::path());
            perf::set_stage(Stage::Requested);
            for i in 0..perf::requests() {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300 * i as u64));
                    request_until_answered(port)
                });
            }
            return;
        }
        let pending = matches!(
            state,
            Some(ide_debug::model::BpState::Resolved {
                status: ide_debug::decode::Status::Pending,
                ..
            })
        );
        let warm = pending && !warmed;
        if warm {
            log::info!("perf: debug driver: pending (module not loaded); a warm-up request");
            std::thread::spawn(move || request_until_answered(port));
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            this.update_in(cx, |this, window, cx| {
                this.debug_perf_poll(file, line, warmed || warm, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// A stop was shown (the driver's next step).
    fn debug_perf_shown(
        &mut self,
        handle: ide_debug::model::ProcessHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Mode::Timeline(out)) = perf::mode() else {
            let first = matches!(perf::stage(), Stage::Starting | Stage::Requested);
            match perf::mode() {
                Some(Mode::Break) if first => {
                    perf::set_stage(Stage::Done);
                    self.debug.service.update(cx, |s, cx| s.resume(handle, cx));
                }
                // Hold: evaluations, watches and a tab for screenshots (DBG-05).
                Some(Mode::Hold) if first => {
                    perf::set_stage(Stage::Done);
                    let tab = match std::env::var("IRIDIS_PERF_DEBUG_TAB").as_deref() {
                        Ok("watches") => Some(crate::debug_ui::Tab::Watches),
                        Ok("console") => Some(crate::debug_ui::Tab::Console),
                        Ok("breakpoints") => Some(crate::debug_ui::Tab::Breakpoints),
                        Ok("mailbox") => Some(crate::debug_ui::Tab::Mailbox),
                        Ok("callers") => Some(crate::debug_ui::Tab::Callers),
                        Ok("history") => Some(crate::debug_ui::Tab::History),
                        _ => None,
                    };
                    self.debug.service.update(cx, |s, cx| {
                        for w in perf::exprs("IRIDIS_PERF_DEBUG_WATCH") {
                            s.add_watch(&w, cx);
                        }
                        for e in perf::exprs("IRIDIS_PERF_DEBUG_EVAL") {
                            s.evaluate(&e, cx);
                        }
                        if let Some(t) = tab {
                            s.set_tab(t, cx);
                        }
                    });
                    self.debug_perf_hold_step(cx);
                }
                // DBG-06: the hold driver's further steps.
                Some(Mode::Hold) if perf::stage() == Stage::Done => self.debug_perf_hold_step(cx),
                // The first stop: step over it; `debug.step` runs from here to the shown stop.
                Some(Mode::Step) if first => {
                    perf::set_stage(Stage::Stepped);
                    ide_perf::mark(ide_perf::Phase::DebugStepSent);
                    self.debug
                        .service
                        .update(cx, |s, cx| s.step(ide_debug::wire::StepKind::Over, cx));
                }
                Some(Mode::Step) if perf::stage() == Stage::Stepped => {
                    let sent = self.debug.service.read(cx).step_sent;
                    if let Some((h, at)) = sent
                        && h == handle
                    {
                        let ms = at.elapsed().as_secs_f64() * 1e3;
                        log::info!("perf: debug: step sent → shown {ms:.2} ms");
                        perf::set_stage(Stage::Done);
                        self.debug.service.update(cx, |s, cx| s.resume(handle, cx));
                        crate::perf::reached(ide_perf::Phase::DebugStepShown, cx);
                    }
                }
                _ => {}
            }
            return;
        };
        match perf::stage() {
            // The first stop (of the request, or of the warm-up request).
            Stage::Starting | Stage::Requested => {
                // Load: record every frame from here on.
                perf::STATE.with(|s| s.borrow_mut().1.recording = true);
                window.on_next_frame(frame_tick);
                self.debug.service.update(cx, |s, cx| s.resume(handle, cx));
                let n = perf::storm();
                log::info!("perf: debug driver: storm of {n} requests");
                perf::set_stage(Stage::Storm);
                perf::STATE.with(|s| s.borrow_mut().1.loops_from = Some(Instant::now()));
                let port = perf::port();
                for _ in 0..n {
                    std::thread::spawn(move || request_until_answered(port));
                }
                // Not every request may pause (a refused connection): move on after 60 s.
                let out = out.clone();
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_secs(60))
                        .await;
                    this.update_in(cx, |this, window, cx| {
                        if perf::stage() == Stage::Storm {
                            log::warn!("perf: debug driver: the storm did not all pause");
                            this.debug.service.update(cx, |s, cx| s.resume_all(cx));
                            perf::set_stage(Stage::Loops);
                            this.debug_perf_loops(out, window, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Stage::Storm => {
                let paused = self.debug.service.read(cx).snap.paused.len();
                let done = perf::STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.1.storm_peak = s.1.storm_peak.max(paused);
                    if paused >= perf::storm() && s.1.storm_shown_ms.is_none() {
                        s.1.storm_shown_ms =
                            s.1.loops_from.map(|t| t.elapsed().as_secs_f64() * 1e3);
                        true
                    } else {
                        false
                    }
                });
                if done {
                    log::info!("perf: debug driver: {paused} paused; Resume All, then loops");
                    self.debug.service.update(cx, |s, cx| s.resume_all(cx));
                    perf::set_stage(Stage::Loops);
                    self.debug_perf_loops(out.clone(), window, cx);
                }
            }
            Stage::Loops => self.debug.service.update(cx, |s, cx| s.resume(handle, cx)),
            _ => {}
        }
    }

    /// The hold driver's next step, while `IRIDIS_PERF_DEBUG_STEPS` are left.
    fn debug_perf_hold_step(&mut self, cx: &mut Context<Self>) {
        use std::sync::atomic::Ordering;
        let (n, kind) = perf::hold_steps();
        if perf::HOLD_STEPPED.load(Ordering::Relaxed) >= n {
            return;
        }
        perf::HOLD_STEPPED.fetch_add(1, Ordering::Relaxed);
        self.debug.service.update(cx, |s, cx| s.step(kind, cx));
    }

    /// Request loops for a while, every stop resumed when shown; then the JSON and quit.
    fn debug_perf_loops(&mut self, out: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (port, secs, n) = (perf::port(), perf::secs(), perf::threads());
        let load = cx.background_spawn(async move {
            let until = Instant::now() + secs;
            let threads: Vec<_> = (0..n)
                .map(|_| {
                    std::thread::spawn(move || {
                        while Instant::now() < until {
                            let _ = perf::http_get(port, "/products", Duration::from_secs(30));
                        }
                    })
                })
                .collect();
            for t in threads {
                let _ = t.join();
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            load.await;
            this.update_in(cx, |this, _, cx| {
                // Stops still shown when the loops ended.
                this.debug.service.update(cx, |s, cx| s.resume_all(cx));
                let json = perf::STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.1.recording = false;
                    s.0 = Stage::Done;
                    perf::timeline_json(&s.1)
                });
                match std::fs::write(&out, &json) {
                    Ok(()) => log::info!("perf: debug timeline written to {}", out.display()),
                    Err(e) => log::warn!("perf: could not write {}: {e}", out.display()),
                }
                cx.quit();
            })
            .ok();
        })
        .detach();
    }
}

/// One frame of the timeline: records it and asks for the next (a redraw every frame).
fn frame_tick(window: &mut Window, _: &mut App) {
    let go = perf::STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.1.recording {
            s.1.frames.push(Instant::now());
        }
        s.1.recording
    });
    if go {
        window.refresh();
        window.on_next_frame(frame_tick);
    }
}

/// One GET /products, retried while the server is not up yet (perf driver thread).
fn request_until_answered(port: u16) {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(180) {
        match perf::http_get(port, &perf::path(), Duration::from_secs(120)) {
            Ok(_) => return,
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// A run configuration's arguments and command text, for the job queue and the console.
fn config_args(cfg: &ide_mix::run_config::RunConfig) -> (Vec<String>, String) {
    use ide_mix::run_config::Command;
    let (tool, args): (&str, Vec<String>) = match &cfg.command {
        Command::Mix { task, args } => {
            let mut a = vec![task.clone()];
            a.extend(args.iter().cloned());
            ("mix", a)
        }
        Command::Iex { args } => ("iex", args.clone()),
        Command::Custom { program, args } => (program.as_str(), args.clone()),
    };
    let mut text = String::from(tool);
    for a in &args {
        text.push(' ');
        text.push_str(a);
    }
    (args, text)
}
