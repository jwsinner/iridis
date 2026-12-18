//! The workspace's language features (ticket C-04; ADRs 0241–0245): routing Expert's state,
//! diagnostics and sessions between [`ProjectServices`](crate::services::ProjectServices)
//! and [`Editors`](crate::editor::Editors), the bottom panel (PROBLEMS, REFERENCES), the
//! language actions and the Expert status dialog (state, last crash, Restart).

use crate::design::{TypeScale as _, radius};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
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

    /// Ctrl+Shift+M: opens Problems, or closes the panel when Problems is shown.
    pub(super) fn toggle_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lsp_ui.bottom = match self.lsp_ui.bottom {
            Some(Bottom::Problems) => {
                self.editors.update(cx, |e, cx| e.focus_active(window, cx));
                None
            }
            _ => Some(Bottom::Problems),
        };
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
        let shown = self.lsp_ui.bottom?;
        let theme = cx.theme();
        let (muted, fg, border, bg, hover) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.background,
            theme.list_hover,
        );
        let counts = self.lsp_ui.problems.read(cx).counts();
        let nrefs = self.lsp_ui.references.read(cx).count();
        let tab = |id: &'static str, label: String, which: Bottom, cx: &mut Context<Self>| {
            let on = shown == which;
            div()
                .id(id)
                .px_3()
                .h_full()
                .flex()
                .items_center()
                .text_small()
                .cursor_pointer()
                .text_color(if on { fg } else { muted })
                .when(on, |d| d.border_b_2().border_color(fg))
                .hover(move |s| s.bg(hover))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if which == Bottom::Terminal {
                        this.show_terminal(window, cx);
                    } else {
                        this.lsp_ui.bottom = Some(which);
                    }
                    cx.notify();
                }))
        };
        let problems_label = if counts.errors + counts.warnings + counts.other == 0 {
            "PROBLEMS".to_owned()
        } else {
            format!(
                "PROBLEMS  {} {} · {} {}",
                counts.errors,
                if counts.errors == 1 {
                    "error"
                } else {
                    "errors"
                },
                counts.warnings,
                if counts.warnings == 1 {
                    "warning"
                } else {
                    "warnings"
                }
            )
        };
        let refs_label = if nrefs == 0 {
            "REFERENCES".to_owned()
        } else {
            format!("REFERENCES  {nrefs}")
        };
        let content: AnyElement = match shown {
            Bottom::Problems => self.lsp_ui.problems.clone().into_any_element(),
            Bottom::References => self.lsp_ui.references.clone().into_any_element(),
            Bottom::Run => self.tests_ui.dock.clone().into_any_element(),
            Bottom::Results => self.tests_ui.results.clone().into_any_element(),
            Bottom::Console => self.runtime.console.clone().into_any_element(),
            Bottom::Terminal => self.terminal.panel.clone().into_any_element(),
        };
        let terminal_label = if self.terminal.panel.read(cx).active_count() > 0 {
            "TERMINAL  ●".to_owned()
        } else {
            "TERMINAL".to_owned()
        };
        let console_label = if self.runtime.service.read(cx).active() {
            "CONSOLE  ●".to_owned()
        } else {
            "CONSOLE".to_owned()
        };
        let run_label = if self.tests_ui.dock.read(cx).mix_active()
            || self.tests_ui.service.read(cx).active_run().is_some()
        {
            "RUN  ●".to_owned()
        } else {
            "RUN".to_owned()
        };
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(bg)
                .border_t_1()
                .border_color(border)
                .child(
                    div()
                        .h(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(tab("bottom-problems", problems_label, Bottom::Problems, cx))
                        .child(tab("bottom-references", refs_label, Bottom::References, cx))
                        .child(tab("bottom-run", run_label, Bottom::Run, cx))
                        .child(tab(
                            "bottom-results",
                            "TEST RESULTS".to_owned(),
                            Bottom::Results,
                            cx,
                        ))
                        .child(tab("bottom-console", console_label, Bottom::Console, cx))
                        .child(tab("bottom-terminal", terminal_label, Bottom::Terminal, cx))
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("bottom-close")
                                .px_3()
                                .h_full()
                                .flex()
                                .items_center()
                                .text_small()
                                .text_color(muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .child("Close")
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
                ExpertState::Ready => "Expert is ready: definitions, hover, completion and \
                                       diagnostics work."
                    .into(),
                ExpertState::Crashed { reason, .. } => {
                    format!("Expert stopped unexpectedly ({reason}).").into()
                }
                ExpertState::Failed(why) => why.clone(),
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
                .w(px(640.))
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
