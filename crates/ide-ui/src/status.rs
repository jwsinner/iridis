//! Status bar: project, file path, line:col, language, Elixir toolchain, transient notices.
//!
//! Its own entity so that cursor movement (which notifies the editor) re-renders only this
//! strip, not the workspace.

use gpui_kit::component::input::EditorState;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::toolchain::ElixirProbe;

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

/// The status bar.
pub struct StatusBar {
    project: SharedString,
    path: SharedString,
    language: SharedString,
    editor: Option<Entity<EditorState>>,
    toolchain: Toolchain,
    notice: Option<SharedString>,
    notice_task: Option<Task<()>>,
    _editor_sub: Option<Subscription>,
}

impl StatusBar {
    /// Empty bar.
    pub fn new() -> Self {
        Self {
            project: SharedString::new_static(""),
            path: SharedString::new_static(""),
            language: SharedString::new_static(""),
            editor: None,
            toolchain: Toolchain::NoProject,
            notice: None,
            notice_task: None,
            _editor_sub: None,
        }
    }

    /// Set the project name.
    pub fn set_project(&mut self, name: SharedString, cx: &mut Context<Self>) {
        self.project = name;
        cx.notify();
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
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(tc_color)
                        .child(Icon::new(IconName::SquareTerminal).xsmall())
                        .child(tc_text),
                )
            })
    }
}
