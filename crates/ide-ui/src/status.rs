//! Status bar: project, trust state, file path, line:col, language, Elixir toolchain,
//! Expert's state and the Problems counts (C-04), transient notices. The trust item is always visible while a folder is open (G1: "trust
//! state clear"; ADR 0135); clicking it emits [`StatusEvent::Trust`].
//!
//! Its own entity so that cursor movement (which notifies the editor) re-renders only this
//! strip, not the workspace.

use gpui_kit::component::input::EditorState;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::toolchain::ElixirProbe;

use crate::lsp::ExpertState;
use crate::problems::Counts;

/// Elixir toolchain state shown in the status bar.
#[derive(Clone, Debug)]
pub enum Toolchain {
    /// No folder is open: nothing to resolve (and nothing is run for "no project").
    NoProject,
    /// Resolution running.
    Checking,
    /// Untrusted project: found and declared versions read from files, never run (ADR 0131).
    Unverified(SharedString),
    /// The toolchain was run (trusted project).
    Done(ElixirProbe),
}

/// The open folder's trust state, as the status bar shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustBadge {
    /// No folder open.
    None,
    /// Untrusted: restricted mode.
    Restricted,
    /// Trusted; `via` names the trusted ancestor when the trust is inherited.
    Trusted {
        /// The ancestor whose trust covers the folder.
        via: Option<SharedString>,
    },
}

/// Events for the workspace.
pub enum StatusEvent {
    /// The trust item was clicked.
    Trust,
    /// The Expert item was clicked.
    Expert,
    /// The problem counts were clicked.
    Problems,
    /// The tests item was clicked (opens the run dock).
    Tests,
    /// The git item was clicked (CHANGES, refreshed).
    Git,
    /// The toolchain item was clicked (the toolchain doctor; C-14).
    Toolchain,
    /// The warm-up item was clicked (opens the run dock at the warm-up's job).
    Warm,
}

/// How the warm-up item is drawn (C-08; ADR 0401).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarmTone {
    /// Queued, running, or paused for the user's build.
    Busy,
    /// Finished (warmed, skipped or cancelled).
    Done,
    /// It failed: a non-modal warning (the item stays until the next open or warm-up).
    Warning,
}

/// The status bar.
pub struct StatusBar {
    project: SharedString,
    trust: TrustBadge,
    path: SharedString,
    language: SharedString,
    editor: Option<Entity<EditorState>>,
    toolchain: Toolchain,
    notice: Option<SharedString>,
    notice_task: Option<Task<()>>,
    _editor_sub: Option<Subscription>,
    expert: ExpertState,
    problems: Counts,
    /// The tests item: text, and whether something failed.
    tests: Option<(SharedString, bool)>,
    /// The git item: branch text and the number of changed paths.
    git: Option<(SharedString, usize)>,
    /// The warm-up item (C-08): text and tone.
    warm: Option<(SharedString, WarmTone)>,
}

impl StatusBar {
    /// Empty bar.
    pub fn new() -> Self {
        Self {
            project: SharedString::new_static(""),
            trust: TrustBadge::None,
            path: SharedString::new_static(""),
            language: SharedString::new_static(""),
            editor: None,
            toolchain: Toolchain::NoProject,
            notice: None,
            notice_task: None,
            _editor_sub: None,
            expert: ExpertState::Off("folder not trusted".into()),
            problems: Counts::default(),
            tests: None,
            git: None,
            warm: None,
        }
    }

    /// The git item (`None`: no repository; C-09).
    pub fn set_git(&mut self, g: Option<(SharedString, usize)>, cx: &mut Context<Self>) {
        if self.git != g {
            self.git = g;
            cx.notify();
        }
    }

    /// The warm-up item (`None`: hidden).
    pub fn set_warm(&mut self, w: Option<(SharedString, WarmTone)>, cx: &mut Context<Self>) {
        if self.warm != w {
            self.warm = w;
            cx.notify();
        }
    }

    /// The tests item (`None`: hidden).
    pub fn set_tests(&mut self, t: Option<(SharedString, bool)>, cx: &mut Context<Self>) {
        if self.tests != t {
            self.tests = t;
            cx.notify();
        }
    }

    /// Expert's state.
    pub fn set_expert(&mut self, s: ExpertState, cx: &mut Context<Self>) {
        if self.expert != s {
            self.expert = s;
            cx.notify();
        }
    }

    /// The Problems counts.
    pub fn set_problems(&mut self, c: Counts, cx: &mut Context<Self>) {
        if self.problems != c {
            self.problems = c;
            cx.notify();
        }
    }

    /// Set the project name.
    pub fn set_project(&mut self, name: SharedString, cx: &mut Context<Self>) {
        self.project = name;
        cx.notify();
    }

    /// Set the trust state.
    pub fn set_trust(&mut self, t: TrustBadge, cx: &mut Context<Self>) {
        if self.trust != t {
            self.trust = t;
            cx.notify();
        }
    }

    /// Follow the active editor (or none).
    pub fn set_active(
        &mut self,
        path: SharedString,
        language: SharedString,
        editor: Option<Entity<EditorState>>,
        cx: &mut Context<Self>,
    ) {
        self._editor_sub = editor
            .as_ref()
            .map(|e| cx.observe(e, |_, _, cx| cx.notify()));
        self.path = path;
        self.language = language;
        self.editor = editor;
        cx.notify();
    }

    /// Set the toolchain state.
    pub fn set_toolchain(&mut self, t: Toolchain, cx: &mut Context<Self>) {
        self.toolchain = t;
        cx.notify();
    }

    /// Toolchain state (for the About panel).
    pub fn toolchain(&self) -> &Toolchain {
        &self.toolchain
    }

    /// Show `msg` for a few seconds.
    pub fn notice(&mut self, msg: SharedString, cx: &mut Context<Self>) {
        self.notice = Some(msg);
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(4))
                .await;
            this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl EventEmitter<StatusEvent> for StatusBar {}

impl Render for StatusBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border, muted, fg, warn, ok) = (
            theme.status_bar,
            theme.status_bar_border,
            theme.muted_foreground,
            theme.foreground,
            theme.warning,
            theme.success,
        );
        let pos = self.editor.as_ref().map(|e| {
            let p = e.read(cx).cursor_position();
            format!("Ln {}, Col {}", p.line + 1, p.character + 1)
        });
        let (tc_text, tc_color): (SharedString, Hsla) = match &self.toolchain {
            Toolchain::NoProject => ("".into(), muted),
            Toolchain::Checking => ("Elixir: checking…".into(), muted),
            Toolchain::Unverified(s) => (format!("{s} (not verified)").into(), muted),
            Toolchain::Done(ElixirProbe::Found { version, otp, .. }) => (
                match otp {
                    Some(otp) => format!("Elixir {version} · OTP {otp}").into(),
                    None => format!("Elixir {version}").into(),
                },
                ok,
            ),
            Toolchain::Done(ElixirProbe::Broken { reason, .. }) => {
                (format!("Elixir: {reason}").into(), warn)
            }
            Toolchain::Done(ElixirProbe::NotFound) => ("Elixir not found".into(), warn),
        };
        let item = |s: SharedString| div().px_2().child(s);
        let trust = match &self.trust {
            TrustBadge::None => None,
            TrustBadge::Restricted => Some((
                IconName::TriangleAlert,
                SharedString::new_static("Restricted"),
                warn,
            )),
            TrustBadge::Trusted { via: None } => Some((
                IconName::CircleCheck,
                SharedString::new_static("Trusted"),
                fg,
            )),
            TrustBadge::Trusted { via: Some(v) } => Some((
                IconName::CircleCheck,
                SharedString::from(format!("Trusted (via {v})")),
                fg,
            )),
        };
        let hover = cx.theme().list_hover;
        let danger = cx.theme().danger;
        // Expert: hidden while off (the trust item already says why nothing runs).
        let expert = (!matches!(self.expert, ExpertState::Off(_))).then(|| {
            let (icon, color) = match &self.expert {
                ExpertState::Ready => (IconName::CircleCheck, muted),
                ExpertState::Crashed { .. } | ExpertState::Failed(_) => (IconName::CircleX, danger),
                ExpertState::NeedsConsent => (IconName::TriangleAlert, warn),
                _ => (IconName::LoaderCircle, muted),
            };
            div()
                .id("status-expert")
                .px_2()
                .h_full()
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .text_color(color)
                .hover(move |s| s.bg(hover))
                .child(Icon::new(icon).xsmall())
                .child(self.expert.label())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Expert)))
        });
        let c = self.problems;
        let problems = (!matches!(self.expert, ExpertState::Off(_)) || c.errors + c.warnings > 0)
            .then(|| {
                div()
                    .id("status-problems")
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(
                        Icon::new(IconName::CircleX)
                            .xsmall()
                            .text_color(if c.errors > 0 { danger } else { muted }),
                    )
                    .child(format!("{}", c.errors))
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .xsmall()
                            .text_color(if c.warnings > 0 { warn } else { muted }),
                    )
                    .child(format!("{}", c.warnings))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Problems)))
            });
        div()
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .text_xs()
            .text_color(muted)
            .bg(bg)
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(fg)
                    .child(Icon::new(IconName::FolderOpen).xsmall())
                    .child(self.project.clone()),
            )
            .children(trust.map(|(icon, label, color)| {
                div()
                    .id("status-trust")
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(color)
                    .hover(move |s| s.bg(hover))
                    .child(Icon::new(icon).xsmall())
                    .child(label)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Trust)))
            }))
            .children(self.git.clone().map(|(branch, dirty)| {
                div()
                    .id("status-git")
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(fg)
                    .hover(move |s| s.bg(hover))
                    .child(Icon::new(gpui_kit::assets::IconName::GitBranch).xsmall())
                    .child(branch)
                    .when(dirty > 0, |d| {
                        d.child(div().text_color(muted).child(format!("· {dirty} changed")))
                    })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Git)))
            }))
            .children(problems)
            .children(self.tests.clone().map(|(text, failed)| {
                div()
                    .id("status-tests")
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(if failed { danger } else { muted })
                    .hover(move |s| s.bg(hover))
                    .child(Icon::new(gpui_kit::assets::IconName::FlaskConical).xsmall())
                    .child(text)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Tests)))
            }))
            .children(self.warm.clone().map(|(text, tone)| {
                let (icon, color) = match tone {
                    WarmTone::Busy => (IconName::LoaderCircle, muted),
                    WarmTone::Done => (IconName::CircleCheck, muted),
                    WarmTone::Warning => (IconName::TriangleAlert, warn),
                };
                div()
                    .id("status-warm")
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(color)
                    .hover(move |s| s.bg(hover))
                    .child(Icon::new(icon).xsmall())
                    .child(text)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Warm)))
            }))
            .child(item(self.path.clone()).truncate())
            .children(
                self.notice
                    .clone()
                    .map(|n| div().px_2().text_color(fg).child(n)),
            )
            .child(div().flex_1())
            .children(pos.map(|p| item(p.into())))
            .when(!self.language.is_empty(), |d| {
                d.child(item(self.language.clone()))
            })
            .when(!tc_text.is_empty(), |d| {
                d.child(
                    div()
                        .id("status-toolchain")
                        .px_2()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_color(tc_color)
                        .hover(move |s| s.bg(hover))
                        .child(Icon::new(IconName::SquareTerminal).xsmall())
                        .child(tc_text)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Toolchain))),
                )
            })
            .children(expert)
    }
}
