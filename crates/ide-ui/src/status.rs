//! Status bar: project, trust state, file path, line:col, language, Elixir toolchain,
//! Expert's state and the Problems counts (C-04), transient notices. The trust item is always visible while a folder is open (G1: "trust
//! state clear"; ADR 0135); clicking it emits [`StatusEvent::Trust`].
//!
//! Its own entity so that cursor movement (which notifies the editor) re-renders only this
//! strip, not the workspace.

use crate::design::TypeScale as _;
use gpui_kit::component::input::EditorState;
use gpui_kit::component::{Icon, IconName};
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
    /// The toolchain item was clicked (the toolchain doctor; C-14).
    Toolchain,
    /// The warm-up item was clicked (opens the run dock at the warm-up's job).
    Warm,
    /// The Credo/Dialyzer item was clicked (opens Problems; C-22).
    Lint,
    /// The notice's action was clicked ("Undo" after a delete; ADR 1092).
    NoticeAction,
    /// The "File watching limited" item was clicked (ADR 1150).
    Watching,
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
    /// The notice's action label ("Undo"), clicked: [`StatusEvent::NoticeAction`].
    notice_action: Option<SharedString>,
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
    /// Credo's or Dialyzer's run (C-22): text and tone (the warm-up's tones).
    lint: Option<(SharedString, WarmTone)>,
    /// Vim mode's badge, pending keys and macro recording (V-01; `None`: Vim mode off).
    vim: Option<crate::vim::Status>,
    /// An OS limit keeps some folders unwatched (VSC-12; ADR 1150): the item stays until
    /// every folder is watched again or the folder closes.
    watching: Option<ide_fs::watch::WatchLimit>,
}

impl StatusBar {
    /// The project's name (the toolbar shows it too).
    pub fn project(&self) -> SharedString {
        self.project.clone()
    }

    /// The branch and the number of changed paths (the toolbar shows them too).
    pub fn git(&self) -> Option<&(SharedString, usize)> {
        self.git.as_ref()
    }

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
            notice_action: None,
            notice_task: None,
            _editor_sub: None,
            expert: ExpertState::Off("folder not trusted".into()),
            problems: Counts::default(),
            tests: None,
            git: None,
            warm: None,
            lint: None,
            vim: None,
            watching: None,
        }
    }

    /// The watch limit item (`None`: hidden).
    pub fn set_watching(&mut self, w: Option<ide_fs::watch::WatchLimit>, cx: &mut Context<Self>) {
        if self.watching != w {
            self.watching = w;
            cx.notify();
        }
    }

    /// Whether the watch limit item is shown.
    pub fn watching(&self) -> Option<ide_fs::watch::WatchLimit> {
        self.watching
    }

    /// Vim mode's state (`None`: Vim mode is off and the badge is hidden).
    pub fn set_vim(&mut self, v: Option<crate::vim::Status>, cx: &mut Context<Self>) {
        if self.vim != v {
            self.vim = v;
            cx.notify();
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

    /// The Credo/Dialyzer item (`None`: hidden).
    pub fn set_lint(&mut self, l: Option<(SharedString, WarmTone)>, cx: &mut Context<Self>) {
        if self.lint != l {
            self.lint = l;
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

    /// The items as the journey probe reports them (F-03a; ADR 0620).
    pub fn journey_json(&self) -> serde_json::Value {
        let toolchain = match &self.toolchain {
            Toolchain::NoProject => "none".to_owned(),
            Toolchain::Checking => "checking".to_owned(),
            Toolchain::Unverified(s) => format!("unverified: {s}"),
            Toolchain::Done(p) => format!("{p:?}"),
        };
        let trust = match &self.trust {
            TrustBadge::None => "none",
            TrustBadge::Restricted => "restricted",
            TrustBadge::Trusted { .. } => "trusted",
        };
        serde_json::json!({
            "project": self.project.as_ref(),
            "trust": trust,
            "path": self.path.as_ref(),
            "toolchain": toolchain,
            "notice": self.notice.as_ref().map(|n| n.to_string()),
            "notice_action": self.notice_action.as_ref().map(|n| n.to_string()),
            "expert": self.expert.label().as_ref(),
            "expert_state": format!("{:?}", self.expert),
            "problems": { "errors": self.problems.errors, "warnings": self.problems.warnings },
            "tests": self.tests.as_ref().map(|(t, f)| serde_json::json!({ "text": t.as_ref(), "failing": f })),
            "git": self.git.as_ref().map(|(b, n)| serde_json::json!({ "branch": b.as_ref(), "changed": n })),
            "warm": self.warm.as_ref().map(|(t, _)| t.to_string()),
            "lint": self.lint.as_ref().map(|(t, _)| t.to_string()),
            "watching": self.watching.map(|w| format!("{w:?}")),
            "vim": self.vim.as_ref().map(|v| v.mode),
            "vim_cmdline": self.vim.as_ref().and_then(|v| v.cmdline.as_ref()).map(|(p, t)| format!("{p}{t}")),
            "vim_showcmd": self.vim.as_ref().map(|v| v.showcmd.clone()),
        })
    }

    /// Toolchain state (for the About panel).
    pub fn toolchain(&self) -> &Toolchain {
        &self.toolchain
    }

    /// Show `msg` for a few seconds.
    pub fn notice(&mut self, msg: SharedString, cx: &mut Context<Self>) {
        self.show_notice(msg, None, NOTICE_SECS, cx);
    }

    /// Show `msg` for longer than a plain notice (instructions to read).
    pub fn notice_long(&mut self, msg: SharedString, cx: &mut Context<Self>) {
        self.show_notice(msg, None, ACTION_NOTICE_SECS, cx);
    }

    /// Show `msg` with a clickable `action` after it ("Moved user.ex to the Trash · Undo"),
    /// longer than a plain notice so there is time to click.
    pub fn notice_with_action(
        &mut self,
        msg: SharedString,
        action: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.show_notice(msg, Some(action), ACTION_NOTICE_SECS, cx);
    }

    fn show_notice(
        &mut self,
        msg: SharedString,
        action: Option<SharedString>,
        secs: u64,
        cx: &mut Context<Self>,
    ) {
        crate::journey::notice(&msg);
        self.notice = Some(msg);
        self.notice_action = action;
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(secs))
                .await;
            this.update(cx, |this, cx| {
                this.notice = None;
                this.notice_action = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl EventEmitter<StatusEvent> for StatusBar {}

/// How long a notice shows, and one with an action (time to reach for it).
const NOTICE_SECS: u64 = 4;
const ACTION_NOTICE_SECS: u64 = 10;

/// The mode badge's fill (its text is the full colour).
const VIM_BADGE_ALPHA: f32 = 0.18;

/// The mode badge (a filled pill coloured by mode), then the keys of an unfinished command
/// and `recording @q`.
fn vim_badge(v: &crate::vim::Status, p: &crate::design::Palette) -> Div {
    use crate::design::{radius, size, space};
    let tone = match v.mode {
        "INSERT" | "(INSERT)" => p.success,
        "VISUAL" | "V-LINE" | "V-BLOCK" => p.warning,
        "REPLACE" => p.danger,
        "COMMAND" | "SEARCH" => p.info,
        _ => p.accent,
    };
    div()
        .flex()
        .items_center()
        .gap(space::S1)
        .pr(space::S1)
        .child(
            div()
                .h(size::ICON_BUTTON_SM)
                .px(space::S1_5)
                .flex()
                .items_center()
                .rounded(radius::SM)
                .bg(tone.opacity(VIM_BADGE_ALPHA))
                .text_color(tone)
                .font_weight(FontWeight::SEMIBOLD)
                .child(v.mode),
        )
        .when(!v.showcmd.is_empty(), |d| {
            d.child(
                div()
                    .text_color(p.text)
                    .child(SharedString::from(v.showcmd.clone())),
            )
        })
        .children(v.recording.map(|r| {
            div()
                .text_color(p.danger)
                .child(SharedString::from(format!("recording @{r}")))
        }))
}

impl Render for StatusBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::design::{self, icon, radius, size, space};
        let p = *design::colors(cx);
        let (muted, fg, warn, ok, danger, hover) = (
            p.text_muted,
            p.text,
            p.warning,
            p.success,
            p.danger,
            p.hover,
        );
        let pos = self.editor.as_ref().map(|e| {
            let p = e.read(cx).cursor_position();
            format!("{}:{}", p.line + 1, p.character + 1)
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
                muted,
            ),
            Toolchain::Done(ElixirProbe::Broken { reason, .. }) => {
                (format!("Elixir: {reason}").into(), warn)
            }
            Toolchain::Done(ElixirProbe::NotFound) => ("Elixir not found".into(), warn),
        };
        let found = matches!(self.toolchain, Toolchain::Done(ElixirProbe::Found { .. }));
        // One status item: a rounded hover pill, the bar's full height minus an inset.
        let item = |id: &'static str| {
            div()
                .id(id)
                .h(size::ICON_BUTTON_SM)
                .px(space::S1_5)
                .flex()
                .items_center()
                .gap(space::S1)
                .rounded(radius::SM)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(fg))
        };
        let text = |s: SharedString| div().px(space::S1_5).child(s);
        let trust = match &self.trust {
            TrustBadge::None => None,
            TrustBadge::Restricted => Some((
                IconName::TriangleAlert,
                SharedString::new_static("Restricted Mode"),
                warn,
            )),
            TrustBadge::Trusted { via: None } => Some((
                IconName::CircleCheck,
                SharedString::new_static("Trusted"),
                muted,
            )),
            TrustBadge::Trusted { via: Some(v) } => Some((
                IconName::CircleCheck,
                SharedString::from(format!("Trusted (via {v})")),
                muted,
            )),
        };
        // Expert: hidden while off (the trust item already says why nothing runs).
        let expert = (!matches!(self.expert, ExpertState::Off(_))).then(|| {
            let (icon_name, color) = match &self.expert {
                ExpertState::Ready => (IconName::CircleCheck, muted),
                ExpertState::Crashed { .. } | ExpertState::Failed(_) | ExpertState::NoEngine(_) => {
                    (IconName::CircleX, danger)
                }
                ExpertState::NeedsConsent | ExpertState::Stuck(_) => {
                    (IconName::TriangleAlert, warn)
                }
                _ => (IconName::LoaderCircle, muted),
            };
            item("status-expert")
                .text_color(color)
                .child(Icon::new(icon_name).size(icon::XS))
                .child(self.expert.label())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Expert)))
        });
        let c = self.problems;
        let problems = (!matches!(self.expert, ExpertState::Off(_)) || c.errors + c.warnings > 0)
            .then(|| {
                item("status-problems")
                    .text_color(muted)
                    .child(
                        Icon::new(IconName::CircleX)
                            .size(icon::XS)
                            .text_color(if c.errors > 0 { danger } else { muted }),
                    )
                    .child(format!("{}", c.errors))
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(icon::XS)
                            .text_color(if c.warnings > 0 { warn } else { muted }),
                    )
                    .child(format!("{}", c.warnings))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Problems)))
            });
        div()
            .h(size::STATUS_BAR)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S0_5)
            .px(space::S1_5)
            .text_small()
            .text_color(muted)
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.border)
            // Vim mode first, where Vim users look for it (ADR 0682).
            .children(self.vim.as_ref().map(|v| vim_badge(v, &p)))
            // The project and its branch are in the toolbar (ADR 0453).
            .children(trust.map(|(icon_name, label, color)| {
                item("status-trust")
                    .text_color(color)
                    .child(Icon::new(icon_name).size(icon::XS))
                    .child(label)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Trust)))
            }))
            .children(problems)
            .children(self.tests.clone().map(|(text, failed)| {
                item("status-tests")
                    .text_color(if failed { danger } else { muted })
                    .child(Icon::new(gpui_kit::assets::IconName::FlaskConical).size(icon::XS))
                    .child(text)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Tests)))
            }))
            .children(self.warm.clone().map(|(text, tone)| {
                let (icon_name, color) = match tone {
                    WarmTone::Busy => (IconName::LoaderCircle, muted),
                    WarmTone::Done => (IconName::CircleCheck, muted),
                    WarmTone::Warning => (IconName::TriangleAlert, warn),
                };
                item("status-warm")
                    .text_color(color)
                    .child(Icon::new(icon_name).size(icon::XS))
                    .child(text)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Warm)))
            }))
            .children(self.lint.clone().map(|(text, tone)| {
                let (icon_name, color) = match tone {
                    WarmTone::Busy => (IconName::LoaderCircle, muted),
                    WarmTone::Done => (IconName::CircleCheck, muted),
                    WarmTone::Warning => (IconName::TriangleAlert, warn),
                };
                item("status-lint")
                    .text_color(color)
                    .child(Icon::new(icon_name).size(icon::XS))
                    .child(text)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Lint)))
            }))
            .children(self.watching.map(|_| {
                item("status-watching")
                    .text_color(warn)
                    .child(Icon::new(IconName::TriangleAlert).size(icon::XS))
                    .child("File watching limited")
                    .tooltip(|window, cx| {
                        let t = SharedString::new_static(
                            "Some folders aren't watched: changes there show when the window \
                             regains focus. Click for how to raise the limit.",
                        );
                        gpui_kit::component::tooltip::Tooltip::new(t).build(window, cx)
                    })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Watching)))
            }))
            .child(text(self.path.clone()).min_w_0().truncate())
            .children(
                self.notice
                    .clone()
                    .map(|n| div().px(space::S1_5).text_color(fg).truncate().child(n)),
            )
            .children(self.notice_action.clone().map(|a| {
                item("status-notice-action")
                    .text_color(p.accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(a)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::NoticeAction)))
            }))
            .child(div().flex_1())
            .children(pos.map(|p| text(p.into())))
            .when(!self.language.is_empty(), |d| {
                d.child(text(self.language.clone()))
            })
            .when(!tc_text.is_empty(), |d| {
                d.child(
                    item("status-toolchain")
                        .text_color(tc_color)
                        .child(
                            Icon::new(if found {
                                IconName::CircleCheck
                            } else {
                                IconName::SquareTerminal
                            })
                            .size(icon::XS)
                            .text_color(if found {
                                ok
                            } else {
                                tc_color
                            }),
                        )
                        .child(tc_text)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Toolchain))),
                )
            })
            .children(expert)
    }
}
