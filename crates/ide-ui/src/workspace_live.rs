//! Evaluate and trace in the workspace (C-20; ADRs 0646, 0647): the actions, the targets
//! (the run of the folder, its IEx session, the macro viewer's scratch VM), the
//! confirmation before the first evaluation on a VM that may not be the user's dev VM, the
//! target picker, the gutter marks of traced functions and the Calls tab.

use std::path::PathBuf;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::*;
use ide_mix::TrustedProject;
use ide_runtime::macros::service::VmState;

use super::Workspace;
use super::lsp_ui::Bottom;
use crate::design::{TypeScale as _, size, space};
use crate::live_ui::calls::{CallsEvent, CallsPanel};
use crate::live_ui::{EvalInput, LiveEvent, LiveService, Target, TargetKind, TraceRequest};
use crate::picker::{Payload, PickerItem, PickerMode, PickerSource};
use crate::runtime_ui::RunKind;

/// The workspace's evaluate-and-trace state.
pub(super) struct LiveUi {
    pub service: Entity<LiveService>,
    pub calls: Entity<CallsPanel>,
    /// Files that have trace marks now (their marks are cleared when they go).
    marked: Vec<PathBuf>,
    /// An evaluation the confirmation dialog is asking about.
    asking: Option<(EvalInput, Target)>,
    _subs: Vec<Subscription>,
}

impl LiveUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> LiveUi {
        let service = cx.new(LiveService::new);
        let calls = cx.new(|cx| CallsPanel::new(service.clone(), cx));
        let subs = vec![
            cx.subscribe_in(&service, window, |this, _, ev: &LiveEvent, window, cx| {
                this.live_event(ev, window, cx)
            }),
            cx.subscribe_in(
                &calls,
                window,
                |this, _, ev: &CallsEvent, window, cx| match ev {
                    CallsEvent::Open(path, line) => {
                        let path = match &this.root {
                            Some(root) if path.is_relative() => root.join(path),
                            _ => path.clone(),
                        };
                        if path.is_file() {
                            this.open_file(path, Some(line.saturating_sub(1)), window, cx);
                        }
                    }
                    CallsEvent::TraceAgain(req) => this.live_trace(req.clone(), window, cx),
                },
            ),
        ];
        LiveUi {
            service,
            calls,
            marked: Vec::new(),
            asking: None,
            _subs: subs,
        }
    }
}

impl Workspace {
    /// The open folder's valid trust token (none: nothing is sent, G9).
    fn live_grant(&self, cx: &App) -> Option<TrustedProject> {
        self.services.read(cx).trust_token()
    }

    /// The three targets as they are now (each with why it cannot be used, if not).
    pub(super) fn live_targets(&self, cx: &App) -> Vec<Target> {
        let run = self.runtime.service.read(cx).live_target();
        let starting = self.runtime.service.read(cx).active() && run.is_none();
        let mut out = Vec::with_capacity(3);
        for (kind, want) in [
            (TargetKind::App, RunKind::Run),
            (TargetKind::Iex, RunKind::Iex),
        ] {
            let t = match &run {
                Some(r) if r.kind == want => Target {
                    kind,
                    client: Some(r.client.clone()),
                    vm: r.serial,
                    // A VM without distribution is `nonode@nohost`: say nothing then.
                    detail: r
                        .node
                        .clone()
                        .filter(|n| n != "nonode@nohost")
                        .unwrap_or_default()
                        .into(),
                    unavailable: None,
                    confirm: r.not_dev.clone(),
                    starting: false,
                },
                _ => Target {
                    kind,
                    client: None,
                    vm: 0,
                    detail: SharedString::default(),
                    unavailable: Some(if starting {
                        "Starting: the helper has not attached yet".into()
                    } else if kind == TargetKind::App {
                        "Not running: start it with Run".into()
                    } else {
                        "Not running: start it with Run in IEx".into()
                    }),
                    confirm: None,
                    starting,
                },
            };
            out.push(t);
        }
        let m = &self.macro_ui;
        let (unavailable, detail, starting): (Option<SharedString>, SharedString, bool) =
            match (&m.client, &m.vm) {
                (Some(_), _) => (None, "the project's code, no app".into(), false),
                (None, Some(VmState::Starting)) => {
                    (Some("Starting…".into()), "starting…".into(), true)
                }
                (None, Some(VmState::Failed(why))) => {
                    (Some(why.clone().into()), SharedString::default(), false)
                }
                (None, _) if m.held => (Some("Starting…".into()), "starting…".into(), true),
                (None, _) => (
                    Some("Starts when chosen (a few seconds)".into()),
                    SharedString::default(),
                    false,
                ),
            };
        out.push(Target {
            kind: TargetKind::Scratch,
            client: m.client.clone(),
            vm: m.generation,
            detail,
            unavailable,
            confirm: None,
            starting,
        });
        out
    }

    /// A target came or went (a run attached or stopped, the scratch VM booted): a waiting
    /// evaluation goes, and the trace marks follow.
    pub(super) fn live_targets_changed(&mut self, cx: &mut Context<Self>) {
        let targets = self.live_targets(cx);
        let grant = self.live_grant(cx);
        self.live
            .service
            .update(cx, |s, cx| s.targets_changed(&targets, grant, cx));
    }

    /// Trust was granted or revoked: a revoked grant ends what runs (the helper's requests
    /// carry the grant; ADR 0641) and the scratch VM is let go.
    pub(super) fn live_trust_changed(&mut self, cx: &mut Context<Self>) {
        if self.live_grant(cx).is_none() {
            self.live.service.update(cx, |s, cx| {
                s.reset(
                    "This folder is not trusted: trust it to run code in the app".into(),
                    cx,
                )
            });
        }
    }

    /// Evaluate Selection (Ctrl+Shift+Enter, ⇧⌘↩): the selection, or the cursor's line.
    pub(super) fn evaluate_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = match self.editors.read(cx).eval_input(cx) {
            Ok(i) => i,
            Err(why) => {
                self.status.update(cx, |s, cx| s.notice(why.into(), cx));
                return;
            }
        };
        let targets = self.live_targets(cx);
        let svc = self.live.service.clone();
        let picked = svc.read(cx).pick(&targets).cloned();
        let Some(target) = picked else {
            return;
        };
        // An untrusted folder runs nothing (G9): the card says so, no request is made.
        let Some(grant) = self.live_grant(cx) else {
            svc.update(cx, |s, cx| {
                s.fail(
                    input,
                    target.kind,
                    "This folder is not trusted: trust it to evaluate code in the app".into(),
                    cx,
                )
            });
            return;
        };
        if target.client.is_none() {
            if target.kind == TargetKind::Scratch {
                svc.update(cx, |s, cx| s.wait_for_scratch(input, cx));
                self.macro_hold_scratch(true, window, cx);
                self.live_targets_changed(cx);
            } else {
                let why = target.unavailable.clone().unwrap_or_default();
                svc.update(cx, |s, cx| s.fail(input, target.kind, why, cx));
            }
            return;
        }
        if svc.read(cx).needs_confirm(&target) {
            self.live_confirm(input, target, window, cx);
            return;
        }
        svc.update(cx, |s, cx| s.evaluate(input, &target, Some(grant), cx));
    }

    /// Asks before the first evaluation on a VM that may not be the user's dev VM.
    fn live_confirm(
        &mut self,
        input: EvalInput,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let why = target.confirm.clone().unwrap_or_default();
        let node = target.detail.clone();
        let label = target.kind.label();
        self.live.asking = Some((input, target));
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let p = *crate::design::colors(cx);
            let go = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    weak.update(cx, |this, cx| this.live_confirmed(true, cx))
                        .ok();
                }
            };
            let cancel = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    weak.update(cx, |this, cx| this.live_confirmed(false, cx))
                        .ok();
                }
            };
            let mut line = String::from("The expression runs in the ");
            line.push_str(label);
            if !node.is_empty() {
                line.push_str(" (");
                line.push_str(&node);
                line.push(')');
            }
            line.push_str(" with full access to its data and processes.");
            dialog
                .title("Evaluate in this VM?")
                .w(size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::S2)
                        .text_ui()
                        .child(why.clone())
                        .child(div().text_color(p.text_muted).child(line))
                        .child(
                            div()
                                .text_small()
                                .text_color(p.text_muted)
                                .child("Iridis asks once per VM."),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("live-confirm-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(cancel),
                        )
                        .child(
                            Button::new("live-confirm-go")
                                .label("Evaluate")
                                .primary()
                                .on_click(go),
                        ),
                )
        });
    }

    fn live_confirmed(&mut self, go: bool, cx: &mut Context<Self>) {
        let Some((input, target)) = self.live.asking.take() else {
            return;
        };
        if !go {
            return;
        }
        let grant = self.live_grant(cx);
        self.live.service.update(cx, |s, cx| {
            s.confirm(&target);
            s.evaluate(input, &target, grant, cx)
        });
    }

    /// Evaluate: Choose Target… (the result card's target chip): the three targets, those
    /// that cannot be used now disabled with why.
    pub(super) fn choose_evaluation_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.live_targets(cx);
        let svc = self.live.service.read(cx);
        let current = svc.pick(&targets).map(|t| t.kind);
        let choice = svc.choice;
        let mut items: Vec<PickerItem> = Vec::with_capacity(4);
        items.push(PickerItem {
            label_start: 0,
            label: "Automatic".into(),
            detail: "the running app or IEx session, else the scratch VM".into(),
            right: if choice.is_none() {
                "✓".into()
            } else {
                SharedString::default()
            },
            badge: "",
            payload: Payload::EvalTarget(0),
            disabled: None,
        });
        for (i, t) in targets.iter().enumerate() {
            let mut detail = String::from(t.kind.about());
            if !t.detail.is_empty() && t.client.is_some() {
                detail.push_str(" · ");
                detail.push_str(&t.detail);
            }
            let chosen = choice == Some(t.kind) || (choice.is_none() && current == Some(t.kind));
            items.push(PickerItem {
                label_start: 0,
                label: t.kind.label().into(),
                detail: detail.into(),
                right: if chosen && choice.is_some() {
                    "✓".into()
                } else if t.client.is_some() {
                    "running".into()
                } else {
                    SharedString::default()
                },
                badge: "",
                payload: Payload::EvalTarget(i as u8 + 1),
                // The scratch VM starts when chosen; the others need a run.
                disabled: t
                    .unavailable
                    .clone()
                    .filter(|_| t.kind != TargetKind::Scratch),
            });
        }
        let aliases = vec![""; items.len()];
        self.show_picker(
            PickerMode::EvalTarget,
            PickerSource::Palette(items.into(), aliases),
            window,
            cx,
        );
    }

    /// A target picked in the picker (0: automatic, then [`TargetKind::ALL`]'s order).
    pub(super) fn live_pick_target(&mut self, i: u8, window: &mut Window, cx: &mut Context<Self>) {
        let choice = match i {
            0 => None,
            i => TargetKind::ALL.get(i as usize - 1).copied(),
        };
        self.live.service.update(cx, |s, cx| {
            s.choice = choice;
            cx.notify();
        });
        // The scratch VM boots now, so the next evaluation does not wait for it; another
        // choice lets it go (unless the macro viewer uses it).
        let scratch = choice == Some(TargetKind::Scratch);
        self.macro_hold_scratch(scratch, window, cx);
        let label = choice.map_or("Automatic", TargetKind::label);
        self.status.update(cx, |s, cx| {
            s.notice(format!("Evaluate Selection runs in: {label}").into(), cx)
        });
    }

    /// Trace Calls (palette, the editor's context menu): the function at the cursor.
    pub(super) fn trace_calls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.editors.read(cx).trace_at_cursor(cx) {
            Ok(req) => self.live_trace(req, window, cx),
            Err(why) => self.status.update(cx, |s, cx| s.notice(why.into(), cx)),
        }
    }

    /// Trace Calls from the gutter's breakpoint editor.
    pub(super) fn trace_calls_at(
        &mut self,
        path: PathBuf,
        line: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.editors.read(cx).trace_at_line(&path, line) {
            Ok(req) => self.live_trace(req, window, cx),
            Err(why) => self.status.update(cx, |s, cx| s.notice(why.into(), cx)),
        }
    }

    /// Starts tracing `req` in the running app (or IEx session); the Calls tab shows it.
    fn live_trace(&mut self, req: TraceRequest, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(grant) = self.live_grant(cx) else {
            self.status.update(cx, |s, cx| {
                s.notice(
                    "This folder is not trusted: trust it to trace calls in the app".into(),
                    cx,
                )
            });
            return;
        };
        let targets = self.live_targets(cx);
        let choice = self.live.service.read(cx).choice;
        // Calls happen in the app: the chosen run, else whichever runs.
        let target = targets
            .iter()
            .filter(|t| t.kind != TargetKind::Scratch && t.client.is_some())
            .find(|t| choice.is_none_or(|c| c == t.kind || c == TargetKind::Scratch))
            .cloned();
        let Some(target) = target else {
            self.status.update(cx, |s, cx| {
                s.notice(
                    "Start the app first (Run or Run in IEx): Trace Calls records its calls".into(),
                    cx,
                )
            });
            return;
        };
        self.live
            .service
            .update(cx, |s, cx| s.trace(req, &target, Some(grant), cx));
        self.lsp_ui.bottom = Some(Bottom::Calls);
        cx.notify();
    }

    /// Stop Tracing: every running trace.
    pub(super) fn stop_tracing(&mut self, cx: &mut Context<Self>) {
        let n = self.live.service.update(cx, |s, cx| s.stop_all(cx));
        let msg: SharedString = match n {
            0 => "No trace is running".into(),
            1 => "Stopped the trace".into(),
            n => format!("Stopped {n} traces").into(),
        };
        self.status.update(cx, |s, cx| s.notice(msg, cx));
    }

    /// Show Calls: the Calls tab of the bottom dock.
    pub(super) fn show_calls(&mut self, cx: &mut Context<Self>) {
        self.lsp_ui.bottom = Some(Bottom::Calls);
        cx.notify();
    }

    /// The Calls tab's badge (calls of the shown trace) and live dot (a trace runs).
    pub(super) fn calls_tab_state(&self, cx: &App) -> (Option<SharedString>, bool) {
        let s = self.live.service.read(cx);
        let n = s.shown_trace().map_or(0, |t| t.log.entries.len());
        (
            (n > 0).then(|| SharedString::from(n.to_string())),
            s.running() > 0,
        )
    }

    fn live_event(&mut self, ev: &LiveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            LiveEvent::Notice(msg) => {
                if !msg.is_empty() {
                    let msg = msg.clone();
                    self.status.update(cx, |s, cx| s.notice(msg, cx));
                }
            }
            LiveEvent::TracesChanged => self.live_sync_marks(cx),
            LiveEvent::ResultChanged => {}
        }
    }

    /// The gutter marks of traced functions, per open file.
    fn live_sync_marks(&mut self, cx: &mut Context<Self>) {
        let mut by_file: Vec<(PathBuf, Vec<crate::editor::TraceMark>)> = Vec::new();
        for t in &self.live.service.read(cx).traces {
            if matches!(t.state, crate::live_ui::TraceUiState::Failed(_)) {
                continue;
            }
            let row = t.req.line.saturating_sub(1) as usize;
            let mark = (row, t.live(), t.key);
            match by_file.iter_mut().find(|(p, _)| *p == t.req.path) {
                Some((_, v)) => {
                    // One mark a row: a running trace wins over a finished one.
                    match v.iter_mut().find(|m| m.0 == row) {
                        Some(m) if !m.1 => *m = mark,
                        Some(_) => {}
                        None => v.push(mark),
                    }
                }
                None => by_file.push((t.req.path.clone(), vec![mark])),
            }
        }
        for (_, v) in &mut by_file {
            v.sort_unstable();
        }
        let gone: Vec<PathBuf> = self
            .live
            .marked
            .iter()
            .filter(|p| !by_file.iter().any(|(q, _)| q == *p))
            .cloned()
            .collect();
        self.editors.update(cx, |e, cx| {
            for p in &gone {
                e.set_trace_marks(p, Vec::new(), cx);
            }
            for (p, v) in &by_file {
                e.set_trace_marks(p, v.clone(), cx);
            }
        });
        self.live.marked = by_file.into_iter().map(|(p, _)| p).collect();
        cx.notify();
    }

    /// A file was opened: its trace marks.
    pub(super) fn live_tab_opened(&mut self, cx: &mut Context<Self>) {
        if !self.live.service.read(cx).traces.is_empty() {
            self.live_sync_marks(cx);
        }
    }
}

/// The `IRIDIS_PERF_LIVE` demo driver ([`crate::live_ui::perf`]).
impl Workspace {
    /// Starts the driver once the folder is ready (trusted with a usable toolchain, or
    /// untrusted for its own mode) and the first frame is shown.
    pub(super) fn live_perf_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::live_ui::perf::{self, Mode, Stage};
        let Some(mode) = perf::mode() else { return };
        if perf::stage() != Stage::Idle {
            return;
        }
        let ready = self.ttw.s1_marked
            && match mode {
                Mode::Untrusted => !self.trust_ui.trusted,
                _ => self.services.read(cx).mix_context().is_ok(),
            };
        let Some(root) = self.root.clone().filter(|_| ready) else {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(200))
                    .await;
                this.update_in(cx, |this, window, cx| this.live_perf_start(window, cx))
                    .ok();
            })
            .detach();
            return;
        };
        perf::set_stage(Stage::Starting);
        let file = root.join(perf::file());
        self.open_file(
            file.clone(),
            Some(perf::line().saturating_sub(1)),
            window,
            cx,
        );
        if mode != Mode::Untrusted && !self.runtime.service.read(cx).active() {
            log::info!("perf: live driver: Run");
            self.run_app(RunKind::Run, window, cx);
        }
        self.live_perf_poll(file, window, cx);
    }

    fn live_perf_poll(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        use crate::live_ui::perf::{self, Mode, Stage};
        let Some(mode) = perf::mode() else { return };
        let up = {
            let rt = self.runtime.service.read(cx);
            rt.live_target().is_some() && !rt.slot.as_ref().is_some_and(|s| s.waiting_for_app)
        };
        let opened = self.editors.read(cx).open_paths().contains(&file);
        if !(opened && (up || mode == Mode::Untrusted)) {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(200))
                    .await;
                this.update_in(cx, |this, window, cx| this.live_perf_poll(file, window, cx))
                    .ok();
            })
            .detach();
            return;
        }
        perf::set_stage(Stage::Done);
        match mode {
            Mode::Eval | Mode::Error | Mode::Untrusted => {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                let expr = perf::expr(mode);
                let Some(at) = text.find(&expr) else {
                    log::warn!("perf: live driver: `{expr}` is not in {}", file.display());
                    return;
                };
                self.editors
                    .update(cx, |e, cx| e.select_range(&file, at..at + expr.len(), cx));
                log::info!("perf: live driver: Evaluate Selection `{expr}`");
                let t0 = std::time::Instant::now();
                self.evaluate_selection(window, cx);
                self.live_perf_expand(t0, window, cx);
            }
            Mode::Trace => {
                log::info!("perf: live driver: Trace Calls at line {}", perf::line());
                self.trace_calls_at(file.clone(), perf::line(), window, cx);
                let port = crate::debug_ui::perf::port();
                let (n, path) = (perf::requests(), perf::path());
                std::thread::spawn(move || {
                    for _ in 0..n {
                        std::thread::sleep(std::time::Duration::from_millis(150));
                        let _ = crate::debug_ui::perf::http_get(
                            port,
                            &path,
                            std::time::Duration::from_secs(10),
                        );
                    }
                });
                self.live_perf_trace_done(window, cx);
            }
        }
    }

    /// Expands the value's rows once it shows.
    fn live_perf_expand(
        &mut self,
        t0: std::time::Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::live_ui::EvalState;
        let state = self
            .live
            .service
            .read(cx)
            .result
            .as_ref()
            .map(|r| match &r.state {
                EvalState::Running | EvalState::WaitingForVm => 0,
                EvalState::Value(_) => 1,
                _ => 2,
            });
        match state {
            Some(1) => {
                log::info!(
                    "perf: live driver: value shown {:?} after the request",
                    t0.elapsed()
                );
                for row in crate::live_ui::perf::expand() {
                    self.live.service.update(cx, |s, cx| s.toggle(row, cx));
                }
            }
            Some(0) => {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(20))
                        .await;
                    this.update_in(cx, |this, window, cx| this.live_perf_expand(t0, window, cx))
                        .ok();
                })
                .detach();
            }
            _ => log::info!(
                "perf: live driver: result shown {:?} after the request",
                t0.elapsed()
            ),
        }
    }

    /// Selects a call and opens the popover once the requests were traced.
    fn live_perf_trace_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::live_ui::perf;
        let (n, key) = {
            let s = self.live.service.read(cx);
            (
                s.shown_trace().map_or(0, |t| t.log.entries.len()),
                s.shown_trace().map(|t| t.key),
            )
        };
        if n < perf::requests() {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                this.update_in(cx, |this, window, cx| this.live_perf_trace_done(window, cx))
                    .ok();
            })
            .detach();
            return;
        }
        log::info!("perf: live driver: {n} calls traced");
        let seq = perf::select();
        self.live.calls.update(cx, |c, cx| c.select(seq, cx));
        if perf::popover()
            && let Some(key) = key
        {
            let row = perf::line().saturating_sub(1) as usize;
            self.editors
                .update(cx, |e, cx| e.open_trace_popover(key, row, cx));
        }
    }
}
