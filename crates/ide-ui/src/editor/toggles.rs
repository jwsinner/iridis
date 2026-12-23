//! Editor toggles (B-08; ADR 0778): line numbers, whitespace, indent guides, inline
//! diagnostics and soft wrap, one palette action each, applied to every view of every file
//! and kept in `settings.txt` (`crate::settings::EditorToggles`).

use gpui_kit::component::input::EditorState;
use gpui_kit::*;

use super::{Editors, EditorsEvent};

pub use crate::settings::EditorToggles as Toggles;

/// One toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorToggle {
    /// Line numbers in the gutter.
    LineNumbers,
    /// Whitespace drawn.
    Whitespace,
    /// Indent guides.
    IndentGuides,
    /// Diagnostics underlined in the text.
    InlineDiagnostics,
    /// Soft wrap.
    SoftWrap,
}

impl EditorToggle {
    /// What the status bar says, with the new state.
    pub fn notice(self, on: bool) -> String {
        let what = match self {
            EditorToggle::LineNumbers => "Line numbers",
            EditorToggle::Whitespace => "Whitespace",
            EditorToggle::IndentGuides => "Indent guides",
            EditorToggle::InlineDiagnostics => "Inline diagnostics",
            EditorToggle::SoftWrap => "Soft wrap",
        };
        format!("{what} {}", if on { "on" } else { "off" })
    }
}

impl Toggles {
    /// Flips `t`; returns its new state.
    pub fn flip(&mut self, t: EditorToggle) -> bool {
        let v = match t {
            EditorToggle::LineNumbers => &mut self.line_numbers,
            EditorToggle::Whitespace => &mut self.whitespace,
            EditorToggle::IndentGuides => &mut self.indent_guides,
            EditorToggle::InlineDiagnostics => &mut self.inline_diagnostics,
            EditorToggle::SoftWrap => &mut self.soft_wrap,
        };
        *v = !*v;
        *v
    }

    /// Sets a new editor's view options that differ from the editor's defaults (a new
    /// editor has the defaults, so nothing is done when the user changed nothing).
    pub(super) fn apply(&self, state: &Entity<EditorState>, window: &mut Window, cx: &mut App) {
        if *self == Toggles::default() {
            return;
        }
        self.apply_all(state, window, cx);
    }

    /// Sets every view option of `state`.
    pub(super) fn apply_all(&self, state: &Entity<EditorState>, window: &mut Window, cx: &mut App) {
        let t = *self;
        state.update(cx, |s, cx| {
            s.set_line_number(t.line_numbers, window, cx);
            s.set_show_whitespaces(t.whitespace, window, cx);
            s.set_indent_guides(t.indent_guides, window, cx);
            s.set_soft_wrap(t.soft_wrap, window, cx);
        });
    }
}

impl Editors {
    /// The toggles as read from the settings at startup: applied at the next frame (every
    /// view then exists in a window).
    pub fn set_toggles(&mut self, t: Toggles, cx: &mut Context<Self>) {
        if t != self.toggles {
            self.toggles = t;
            self.toggles_pending = true;
            cx.notify();
        }
    }

    /// The toggles now (to save them).
    pub fn toggles(&self) -> Toggles {
        self.toggles
    }

    /// Flips `t` for every editor; returns its new state.
    pub fn toggle(&mut self, t: EditorToggle, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let on = self.toggles.flip(t);
        self.apply_toggles(window, cx);
        cx.emit(EditorsEvent::Notice(t.notice(on).into()));
        on
    }

    /// Applies the toggles to every view (owners and mirrors) and re-sends diagnostics.
    pub(super) fn apply_toggles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggles_pending = false;
        let t = self.toggles;
        for ix in 0..self.tabs.len() {
            t.apply_all(&self.tabs[ix].state.clone(), window, cx);
            for m in self.tabs[ix]
                .mirrors
                .iter()
                .map(|m| m.state.clone())
                .collect::<Vec<_>>()
            {
                t.apply_all(&m, window, cx);
            }
            self.apply_diags(ix, cx);
        }
        cx.notify();
    }
}
