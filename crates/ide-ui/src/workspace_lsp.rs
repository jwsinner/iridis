//! The workspace's language features (ticket C-04; ADRs 0241–0245): routing Expert's state,
//! diagnostics and sessions between [`ProjectServices`](crate::services::ProjectServices)
//! and [`Editors`](crate::editor::Editors), the bottom panel (PROBLEMS, REFERENCES), the
//! language actions and the Expert status dialog (state, last crash, Restart).

use crate::design::{TypeScale as _, radius, size};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, IconName, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workspace;
use crate::lsp::ExpertState;
use crate::problems::{ProblemsEvent, ProblemsPanel};
use crate::references::{ReferencesEvent, ReferencesPanel};
use crate::services::ServicesEvent;

/// Which tab of the bottom panel is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bottom {
    Problems,
    References,
    /// Test runs and Mix jobs (C-05 step 5).
    Run,
    /// One test's failure cockpit (W2).
    Results,
    /// The app's output or its IEx terminal (Phase E; ADR 0342).
    Console,
    /// Shells and run configurations (C-06; ADRs 0410-0415).
    Terminal,
    /// The debugger (DBG-10).
    Debug,
    /// Traced calls (C-20).
    Calls,
}

/// The bottom panel's entities.
pub(super) struct LspUi {
    pub problems: Entity<ProblemsPanel>,
    pub references: Entity<ReferencesPanel>,
    /// Shown tab, if the panel is open.
    pub bottom: Option<Bottom>,
    _subs: [Subscription; 2],
}

impl LspUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let problems = cx.new(ProblemsPanel::new);
        let references = cx.new(|_| ReferencesPanel::new());
        let subs = [
            cx.subscribe_in(
                &problems,
                window,
                |this, _, ev: &ProblemsEvent, window, cx| match ev {
                    ProblemsEvent::Open(path, at) => {
                        let (path, at) = (path.clone(), *at);
                        this.editors
                            .update(cx, |e, cx| e.jump_to(path, at, true, window, cx));
                    }
                    ProblemsEvent::Fix(path, at) => {
                        let (path, at) = (path.clone(), *at);
                        this.editors
                            .update(cx, |e, cx| e.apply_fix_at(path, at, window, cx));
                    }
                    ProblemsEvent::Run(tool) => this.lint_run(*tool, cx),
                    ProblemsEvent::Cancel(tool) => this.lint_cancel(Some(*tool), cx),
                    ProblemsEvent::Rebuild(tool) => this.lint_rebuild(*tool, cx),
                    ProblemsEvent::Suspect(path, at, message) => {
                        this.suspect_problem(path.clone(), *at, message.to_string(), window, cx)
                    }
                },
            ),
            cx.subscribe_in(
                &references,
                window,
                |this, _, ev: &ReferencesEvent, window, cx| match ev {
                    ReferencesEvent::Open(path, at) => {
                        let (path, at) = (path.clone(), *at);
                        this.editors
                            .update(cx, |e, cx| e.jump_to(path, at, true, window, cx));
                    }
                },
            ),
        ];
        Self {
            problems,
            references,
            bottom: None,
            _subs: subs,
        }
    }
}

impl Workspace {
    /// Language events from the services.
    pub(super) fn lsp_services_event(
        &mut self,
        ev: &ServicesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            ServicesEvent::Expert(state) => {
                let why = match state {
                    ExpertState::Off(why) => Some(format!("Expert is off: {why}.").into()),
                    ExpertState::Failed(why) => Some(format!("Expert failed: {why}").into()),
                    ExpertState::NoEngine(_) => {
                        Some("Expert's engine did not start: restart Expert.".into())
                    }
                    _ => None,
                };
                self.lsp_ui
                    .problems
                    .update(cx, |p, cx| p.set_unavailable(why, cx));
                self.status
                    .update(cx, |s, cx| s.set_expert(state.clone(), cx));
            }
            ServicesEvent::Session => self.editors.update(cx, |e, cx| e.lsp_session_changed(cx)),
            ServicesEvent::Diagnostics(fd) => {
                let fd = fd.clone();
                self.editors
                    .update(cx, |e, cx| e.set_diagnostics(fd, window, cx));
            }
            _ => {}
        }
    }

    /// The editors' Problems store changed.
    pub(super) fn problems_changed(&mut self, cx: &mut Context<Self>) {
        let editors = self.editors.clone();
        let counts = self.lsp_ui.problems.update(cx, |p, cx| {
            p.set(editors.read(cx).problems());
            cx.notify();
            p.counts()
        });
        self.status.update(cx, |s, cx| s.set_problems(counts, cx));
    }

    /// Find References' results arrived.
    pub(super) fn show_references(
        &mut self,
        symbol: SharedString,
        locs: &[ide_lsp::Location],
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        let display = move |p: &std::path::Path| -> SharedString {
            let rel = root
                .as_deref()
                .and_then(|r| p.strip_prefix(r).ok())
                .unwrap_or(p);
            rel.to_string_lossy().replace('\\', "/").into()
        };
        self.lsp_ui
            .references
            .update(cx, |r, cx| r.set(symbol, locs, display, cx));
        self.lsp_ui.bottom = Some(Bottom::References);
        cx.notify();
    }

    /// Ctrl+Shift+M: opens Problems and gives it the keyboard, or closes the panel when
    /// Problems is shown.
    pub(super) fn toggle_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lsp_ui.bottom == Some(Bottom::Problems) {
            self.lsp_ui.bottom = None;
            self.editors.update(cx, |e, cx| e.focus_active(window, cx));
            cx.notify();
        } else {
            self.show_bottom(Bottom::Problems, window, cx);
        }
    }

    /// Shows Problems (the Credo/Dialyzer status item).
    pub(super) fn show_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_bottom(Bottom::Problems, window, cx);
    }

    /// Shows a dock tab and moves the keyboard into it, as IntelliJ's and VS Code's Show
    /// commands do (ADR 1044); Escape gives it back to the editor (ADR 1020). References
    /// keeps the editor's focus: Find References is used while editing.
    pub(super) fn show_bottom(
        &mut self,
        which: Bottom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if which == Bottom::Terminal {
            self.show_terminal(window, cx);
            return;
        }
        self.lsp_ui.bottom = Some(which);
        let f = match which {
            Bottom::Problems => Some(self.lsp_ui.problems.focus_handle(cx)),
            Bottom::Run => Some(self.tests_ui.dock.focus_handle(cx)),
            Bottom::Results => Some(self.tests_ui.results.focus_handle(cx)),
            Bottom::Debug => Some(self.debug.panel.read(cx).focus_handle().clone()),
            Bottom::Calls => Some(self.live.calls.focus_handle(cx)),
            Bottom::Console => {
                self.runtime
                    .console
                    .update(cx, |c, cx| c.focus_view(window, cx));
                None
            }
            Bottom::References | Bottom::Terminal => None,
        };
        if let Some(f) = f {
            window.focus(&f, cx);
        }
        cx.notify();
    }

    /// Runs one of the editor's own actions (palette entries) in the active editor.
    pub(super) fn editor_action(
        &mut self,
        action: Box<dyn Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editors.read(cx).active().is_none() {
            self.status
                .update(cx, |s, cx| s.notice("Open a file first".into(), cx));
            return;
        }
        self.editors.update(cx, |e, cx| e.focus_active(window, cx));
        // After the focus change is applied, so the action reaches the editor.
        window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
    }

    /// The bottom panel (PROBLEMS / REFERENCES tabs), if open.
    pub(super) fn render_bottom(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::design::{self, radius, size, space, ui};
        let shown = self.lsp_ui.bottom?;
        let p = *design::colors(cx);
        let counts = self.lsp_ui.problems.read(cx).counts();
        let nrefs = self.lsp_ui.references.read(cx).count();
        // Title-case tabs with a count or a running dot after the name (ADR 0453).
        let tab = |id: &'static str,
                   label: &'static str,
                   extra: Option<SharedString>,
                   live: bool,
                   which: Bottom,
                   cx: &mut Context<Self>| {
            let on = shown == which;
            let (hover, fg, muted, sel) = (p.hover, p.text, p.text_muted, p.selected_inactive);
            div()
                .id(id)
                .h(size::ICON_BUTTON)
                .px(space::S2)
                .flex()
                .items_center()
                .gap(space::S1_5)
                .rounded(radius::SM)
                .cursor_pointer()
                .text_color(if on { fg } else { muted })
                .when(on, move |d| d.bg(sel))
                .when(!on, move |d| d.hover(move |s| s.bg(hover).text_color(fg)))
                .child(label)
                .children(extra.map(|e| ui::badge(e, None, cx)))
                .when(live, |d| {
                    d.child(div().size(size::DOT).rounded(radius::FULL).bg(p.success))
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.show_bottom(which, window, cx)),
                )
        };
        let problems_extra = (counts.errors + counts.warnings + counts.other > 0)
            .then(|| SharedString::from(format!("{} · {}", counts.errors, counts.warnings)));
        let refs_extra = (nrefs > 0).then(|| SharedString::from(nrefs.to_string()));
        let content: AnyElement = match shown {
            Bottom::Problems => self.lsp_ui.problems.clone().into_any_element(),
            Bottom::References => self.lsp_ui.references.clone().into_any_element(),
            Bottom::Run => self.tests_ui.dock.clone().into_any_element(),
            Bottom::Results => self.tests_ui.results.clone().into_any_element(),
            Bottom::Console => self.runtime.console.clone().into_any_element(),
            Bottom::Terminal => self.terminal.panel.clone().into_any_element(),
            Bottom::Debug => self.debug.panel.clone().into_any_element(),
            Bottom::Calls => self.live.calls.clone().into_any_element(),
        };
        let (debug_extra, debug_live) = self.debug_tab_state(cx);
        let (calls_extra, calls_live) = self.calls_tab_state(cx);
        let calls_shown =
            shown == Bottom::Calls || calls_live || !self.live.service.read(cx).traces.is_empty();
        let terminal_live = self.terminal.panel.read(cx).active_count() > 0;
        let console_live = self.runtime.service.read(cx).active();
        let run_live = self.tests_ui.dock.read(cx).mix_active()
            || self.tests_ui.service.read(cx).active_run().is_some();
        Some(
            div()
                .key_context(crate::actions::DOCK)
                .size_full()
                .flex()
                .flex_col()
                .bg(p.panel)
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .h(size::TAB_STRIP)
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(space::S0_5)
                        .px(space::S1_5)
                        .border_b_1()
                        .border_color(p.border)
                        .child(tab(
                            "bottom-problems",
                            "Problems",
                            problems_extra,
                            false,
                            Bottom::Problems,
                            cx,
                        ))
                        .child(tab(
                            "bottom-references",
                            "References",
                            refs_extra,
                            false,
                            Bottom::References,
                            cx,
                        ))
                        .child(tab("bottom-run", "Run", None, run_live, Bottom::Run, cx))
                        .child(tab(
                            "bottom-results",
                            "Test Results",
                            None,
                            false,
                            Bottom::Results,
                            cx,
                        ))
                        .child(tab(
                            "bottom-console",
                            "Console",
                            None,
                            console_live,
                            Bottom::Console,
                            cx,
                        ))
                        .child(tab(
                            "bottom-debug",
                            "Debug",
                            debug_extra,
                            debug_live,
                            Bottom::Debug,
                            cx,
                        ))
                        .when(calls_shown, |d| {
                            d.child(tab(
                                "bottom-calls",
                                "Calls",
                                calls_extra,
                                calls_live,
                                Bottom::Calls,
                                cx,
                            ))
                        })
                        .child(tab(
                            "bottom-terminal",
                            "Terminal",
                            None,
                            terminal_live,
                            Bottom::Terminal,
                            cx,
                        ))
                        .child(ui::spacer())
                        .child(
                            ui::icon_button("bottom-close", IconName::Close, "Close Panel", cx)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.lsp_ui.bottom = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element(),
        )
    }

    /// The Expert status dialog (status item click, palette): state, last crash, Restart.
    pub(super) fn show_expert_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.services.read(cx).client();
        let (state, crash, trusted) = {
            let c = client.borrow();
            (
                c.state().clone(),
                c.last_crash().cloned(),
                self.services.read(cx).trusted(),
            )
        };
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let theme = cx.theme();
            let (muted, border, mono) = (
                theme.muted_foreground,
                theme.border,
                theme.mono_font_family.clone(),
            );
            let explain: SharedString = match &state {
                ExpertState::Off(why) => format!("Expert is not running: {why}.").into(),
                ExpertState::Waiting => "Waiting for the project's toolchain.".into(),
                ExpertState::NeedsConsent => {
                    "Expert is not installed. Iridis asks before downloading it.".into()
                }
                ExpertState::Downloading(_) => "Downloading Expert (SHA-256 verified).".into(),
                ExpertState::Starting => "Expert is starting.".into(),
                ExpertState::Busy(t, _) => format!("Expert is working: {t}.").into(),
                ExpertState::Stuck(why) => format!(
                    "Expert is still running, but {why}. Restart it to get definitions, \
                     completion and diagnostics back; editing works either way."
                )
                .into(),
                ExpertState::Ready => "Expert is ready: definitions, hover, completion and \
                                       diagnostics work."
                    .into(),
                ExpertState::Crashed { reason, .. } => {
                    format!("Expert stopped unexpectedly ({reason}).").into()
                }
                ExpertState::Failed(why) => why.clone(),
                ExpertState::WaitingForEngine => "Another Iridis window is building or \
                                                  starting Expert's engine in the same cache \
                                                  folder. This one starts when it is done."
                    .into(),
                ExpertState::NoEngine(why) => format!(
                    "Expert is running, but its engine did not start, so definitions, \
                     completion and diagnostics will not come. Restart Expert to build it \
                     again; editing works either way. Expert said: {why}"
                )
                .into(),
            };
            let crash_box = crash.clone().map(|(reason, stderr)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_color(muted)
                            .child(format!("Last crash: {reason}. Its last output:")),
                    )
                    .child(
                        div()
                            .id("expert-stderr")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded(radius::MD)
                            .border_1()
                            .border_color(border)
                            .font_family(mono.clone())
                            .text_small()
                            .whitespace_normal()
                            .child(if stderr.is_empty() {
                                SharedString::new_static("(nothing)")
                            } else {
                                stderr
                            }),
                    )
            });
            let restart = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    weak.update(cx, |this, cx| {
                        let ok = this.services.update(cx, |s, cx| s.restart_expert(cx));
                        let msg = if ok {
                            "Restarting Expert…"
                        } else {
                            "Expert is not running in this folder"
                        };
                        this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                    })
                    .ok();
                }
            };
            dialog
                .title(state.label())
                .w(size::DIALOG)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .child(explain.clone())
                        .child(div().text_color(muted).child(
                            "Expert's own log is in the project's .expert folder. Editing \
                             works without it.",
                        ))
                        .children(crash_box),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("expert-close")
                                .label("Close")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .when(trusted, |f| {
                            f.child(
                                Button::new("expert-restart")
                                    .label("Restart Expert")
                                    .primary()
                                    .on_click(restart.clone()),
                            )
                        }),
                )
        });
    }
}
