//! Which keys insert the selected completion (ADR 0590): Tab, Enter, or both (the default).
//!
//! The editor component sends Enter to an open completion menu and Tab to indenting, and
//! has no setting for it. So the editor area catches both keys in the capture phase, before
//! the editor sees them: Tab with the menu open goes to the menu as Enter would (the
//! component's public `route_overlay_action`), and Enter, when only Tab accepts, closes the
//! menu and then does what Enter does without one. Nothing is read from disk per key: the
//! choice is kept here and set from the settings at startup and by the palette command.

use gpui_kit::base::input::{Enter, IndentInline};
use gpui_kit::*;

use super::Editors;
use crate::settings::CompletionAccept;

impl Editors {
    /// The keys that insert a completion (from the settings).
    pub fn set_completion_accept(&mut self, accept: CompletionAccept) {
        self.completion_accept = accept;
    }

    /// The active editor's completion menu is open.
    fn completion_open(&self, cx: &App) -> Option<Entity<gpui_kit::component::input::EditorState>> {
        let state = self.active()?.state.clone();
        state.read(cx).completion_menu_state().open.then_some(state)
    }

    /// Tab: with the menu open and Tab accepting, insert the selected completion.
    fn completion_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.completion_accept.tab() {
            return;
        }
        let Some(state) = self.completion_open(cx) else {
            return;
        };
        let accept = Enter {
            secondary: false,
            shift: false,
        };
        let handled = state.update(cx, |s, cx| {
            s.route_overlay_action(Box::new(accept), window, cx)
        });
        if handled {
            cx.stop_propagation();
        }
    }

    /// Enter: with the menu open and only Tab accepting, close the menu and let Enter
    /// start a new line.
    fn completion_enter(&mut self, action: &Enter, cx: &mut Context<Self>) {
        if self.completion_accept.enter() || !Enter::is_primary(action) {
            return;
        }
        if let Some(state) = self.completion_open(cx) {
            state.update(cx, |s, cx| s.dismiss_lsp_overlays(cx));
        }
    }

    /// The two capture handlers, on the element that holds the editor.
    pub(super) fn completion_keys(&self, el: Div, cx: &mut Context<Self>) -> Div {
        el.capture_action(
            cx.listener(|this, _: &IndentInline, window, cx| this.completion_tab(window, cx)),
        )
        .capture_action(cx.listener(|this, a: &Enter, _, cx| this.completion_enter(a, cx)))
    }
}
