//! Text input in Vim's normal, visual and command-line modes (VIM-04, VIM-09; ADR 1133).
//!
//! Keys reach the Vim engine through the keystroke interceptor (`vim_keys`). Text can also
//! reach the editor without a keystroke the interceptor could take: a dead key composed by
//! the platform (`^` then `w` on a German Linux layout commits `^` when `w` cancels the
//! composition), an input method's commit (Pinyin, the Microsoft IME), Windows' `WM_CHAR`.
//! The editor's input handler would insert that text, so in normal mode the file changed.
//!
//! While Vim is outside insert mode, this handler is registered after the editor's own (the
//! last one registered for the focused element is the platform's). It hands everything to
//! the editor's handler, except:
//! - committed text goes to the engine as keys ([`crate::vim::Vim::feed_text`]), as Vim
//!   reads what the input method types as typed keys;
//! - composition (marked text) is not shown in the buffer;
//! - printable keys go to key handling before the input method (GPUI's
//!   `prefers_ime_for_printable_keys`, whose own documentation names Vim's normal mode as
//!   the case for `false`), so with an input method on, `j` still moves on macOS.
//!
//! In Replace mode text an input method or a dead key commits goes to the engine as keys
//! too, so it replaces characters as typed keys do (hardening U, ADR 1227). Its composition
//! is shown in the buffer as in insert mode, and taken out again when it is committed, so
//! the platform knows text is being composed: macOS sends Enter to the input method, not to
//! Vim, only while the editor reports marked text (hardening Z, ADR 1274). In insert mode
//! it hands everything on unchanged (until the next frame drops it).

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::EditorState;
use gpui_kit::{
    App, Bounds, ClipboardItem, ElementInputHandler, InputHandler, Pixels, Point,
    TextInputConfiguration, UTF16Selection, WeakEntity, Window,
};

use super::Editors;

/// Where typed text goes, as the engine's mode says (kept by the adapter after each key).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TextRoute {
    /// Insert mode, or Vim off: the editor's.
    #[default]
    Editor,
    /// Replace mode: committed text is keys for the engine, which replaces characters with
    /// it; input methods compose as usual, the composition shown in the buffer until then.
    Replace,
    /// Normal or visual mode: keys for the engine; input methods after key handling.
    Keys,
    /// The command line: keys for the engine; input methods compose as usual (a search
    /// for CJK text).
    Cmdline,
}

/// The editor's input handler, with text outside insert mode turned into Vim keys.
pub(super) struct VimInput {
    pub inner: ElementInputHandler<EditorState>,
    pub editors: WeakEntity<Editors>,
    pub route: Rc<Cell<TextRoute>>,
}

impl VimInput {
    fn keys(&self) -> bool {
        self.route.get() != TextRoute::Editor
    }

    /// Takes a composition shown in the buffer out again, without an edit event (gpui-base
    /// reports marked text to nobody; the text is as it was before the composition). Returns
    /// the composed text.
    fn drop_composition(&mut self, window: &mut Window, cx: &mut App) -> Option<String> {
        let marked = self.inner.marked_text_range(window, cx)?;
        let text = self.inner.text_for_range(marked, &mut None, window, cx);
        self.inner
            .replace_and_mark_text_in_range(None, "", None, window, cx);
        self.inner.unmark_text(window, cx);
        text
    }

    fn to_engine(&self, text: &str, window: &mut Window, cx: &mut App) {
        if let Some(e) = self.editors.upgrade() {
            e.update(cx, |e, cx| e.vim_text_input(text, window, cx));
        }
    }
}

impl InputHandler for VimInput {
    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.inner
            .selected_text_range(ignore_disabled_input, window, cx)
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.inner.marked_text_range(window, cx)
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.inner
            .text_for_range(range_utf16, adjusted_range, window, cx)
    }

    fn replace_text_in_range(
        &mut self,
        replacement_range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.keys() {
            self.inner
                .replace_text_in_range(replacement_range, text, window, cx);
            return;
        }
        // Replace mode's composition goes before its commit replaces as keys (ADR 1274).
        self.drop_composition(window, cx);
        self.to_engine(text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.keys() && self.route.get() != TextRoute::Replace {
            // A composition in normal mode or on the command line: nothing in the buffer;
            // its commit comes as keys.
            return;
        }
        self.inner.replace_and_mark_text_in_range(
            range_utf16,
            new_text,
            new_selected_range,
            window,
            cx,
        );
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        if self.route.get() == TextRoute::Replace {
            // The platform ends a composition keeping its text (a click, a focus change):
            // in Replace mode that text is committed, as keys (ADR 1274).
            match self.drop_composition(window, cx) {
                Some(text) if !text.is_empty() => self.to_engine(&text, window, cx),
                Some(_) => {}
                // A composition taken back to nothing still has its undo group to close.
                None => self.inner.unmark_text(window, cx),
            }
            return;
        }
        self.inner.unmark_text(window, cx);
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut App) {
        if matches!(self.route.get(), TextRoute::Keys | TextRoute::Cmdline) {
            // A platform paste outside insert and Replace mode is not typing; `p` puts.
            return;
        }
        self.inner.paste(item, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.inner.bounds_for_range(range_utf16, window, cx)
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Bounds<Pixels>> {
        self.inner
            .selection_bounds_for_range(range_utf16, window, cx)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.inner.character_index_for_point(point, window, cx)
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.set_selected_text_range(range_utf16, window, cx);
    }

    fn element_bounds(&mut self, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.inner.element_bounds(window, cx)
    }

    fn text_length_utf16(&mut self, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.inner.text_length_utf16(window, cx)
    }

    fn apple_press_and_hold_enabled(&mut self) -> bool {
        self.inner.apple_press_and_hold_enabled()
    }

    fn accepts_text_input(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.inner.accepts_text_input(window, cx)
    }

    fn prefers_ime_for_printable_keys(&mut self, window: &mut Window, cx: &mut App) -> bool {
        match self.route.get() {
            TextRoute::Keys => false,
            TextRoute::Editor | TextRoute::Replace | TextRoute::Cmdline => {
                self.inner.prefers_ime_for_printable_keys(window, cx)
            }
        }
    }

    fn text_input_configuration(
        &mut self,
        window: &mut Window,
        cx: &mut App,
    ) -> TextInputConfiguration {
        self.inner.text_input_configuration(window, cx)
    }

    fn text_input_editable_range(
        &mut self,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Range<usize>> {
        self.inner.text_input_editable_range(window, cx)
    }
}
