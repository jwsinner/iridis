//! New text takes the file's line ending (VSC-13, JB-14, ZED-10, VIM-05; ADR 1112).
//!
//! Documents keep their bytes exactly as read: a CRLF file holds `\r\n` in the editor's rope
//! (gpui-base treats the pair as one line break, and lines end at the `\n`). The editor's
//! own edits insert `\n`: Enter, a paste from an LF clipboard, snippets, completions,
//! Expert's edits, refactors. Left alone they give a CRLF file mixed endings, which git,
//! `mix format --check-formatted` and CI linters then report.
//!
//! So after every edit, [`Editors::match_line_endings`] looks at the bytes the edit inserted
//! (the cheap test: a search for `\n` in the inserted bytes, which typing never has). If
//! they hold a line break of the other kind than the file's ([`ide_doc::LineEnding`], the
//! dominant one when it was read), the edit is undone and done again with its line breaks
//! converted, as one edit: Undo still takes the whole edit back in one step, and the cursors
//! stay where the edit left them. The check that one Undo returns exactly to the text before
//! the edit keeps undo and redo themselves (which restore old text as it was) from being
//! rewritten.
//!
//! Vim mode's edits (`o`, `O`, `p`, `J`, `cc`) go through the same check; its motions treat
//! the `\r` of a pair as part of the line break (`crate::vim::text`). Edits that arrive
//! already converted cost nothing here: formatting (`reformat::with_line_ending`), Replace in
//! Files (`ide-search` converts the replacement), refactorings (`ide-refactor`), generators
//! (`ide-mix`) and dependency edits (`ide-hex`). Text adopted from the file itself (a
//! refactoring's or a reload's result) is marked and skipped (`file_text_edits`).

use std::ops::Range;

use gpui_kit::component::input::{EditorState, InputEditsEvent, Redo, Undo};
use gpui_kit::*;
use ide_doc::{LineEnding, Rope};

use super::Editors;

/// Whether `ev`'s inserted bytes hold a line break `nl` would convert (the bytes around
/// each insertion included, so a `\n` typed after an existing `\r` is not taken for bare).
pub(super) fn needs_converting(nl: LineEnding, ev: &InputEditsEvent) -> bool {
    ev.edits().iter().any(|(e, after)| {
        if e.new_end_byte <= e.start_byte {
            return false;
        }
        let from = e.start_byte.saturating_sub(1);
        let to = (e.new_end_byte + 1).min(after.len());
        let slice = after.slice(from..to);
        // Typing: one chunk, no line break (the common case).
        if slice.chunks().all(|c| !c.as_bytes().contains(&b'\n')) {
            return false;
        }
        let s = slice.to_string();
        // Only breaks whose `\n` was inserted count.
        let inner = e.start_byte - from;
        let len = e.new_end_byte - e.start_byte;
        let b = s.as_bytes();
        (inner..inner + len).any(|i| {
            b[i] == b'\n'
                && match nl {
                    LineEnding::CrLf => i == 0 || b[i - 1] != b'\r',
                    LineEnding::Lf => i > inner && b[i - 1] == b'\r',
                }
        })
    })
}

/// `o`, an offset in the text `fin` of which `fin[s..eb]` became its conversion to `nl`,
/// after the conversion: unchanged before `s`, shifted by the size change after `eb`, and
/// inside by the bytes the conversion added or removed before it.
pub(crate) fn map_offset(o: usize, s: usize, eb: usize, fin: &str, nl: LineEnding) -> usize {
    if o <= s {
        return o;
    }
    let span = &fin[s..eb];
    if o >= eb {
        let grown = nl.convert(span).len() as isize - span.len() as isize;
        (o as isize + grown) as usize
    } else {
        s + nl.convert_offset(span, o - s)
    }
}

impl Editors {
    /// After `ev` reached the document of tab `ix` (the text before it was `before`): give
    /// line breaks it inserted the file's terminator, as described in the module docs.
    /// `true` when the edit was done again converted (its own event follows).
    pub(super) fn match_line_endings(
        &mut self,
        ix: usize,
        before: &Rope,
        ev: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = &self.tabs[ix];
        if tab.read_only {
            return false;
        }
        let Some(nl) = self.store.get(tab.doc).map(|d| d.newline()) else {
            return false;
        };
        if !needs_converting(nl, ev) {
            return false;
        }
        let Some((_, fin)) = ev.edits().last() else {
            return false;
        };
        let state = tab.state.clone();
        // Only the newest edit: a later one is already in the editor (and is checked when
        // its own event arrives).
        if *state.read(cx).text() != *fin {
            return false;
        }
        let fin = fin.clone();
        let sels = state.read(cx).selections();
        let fh = state.read(cx).focus_handle(cx);
        fh.dispatch_action(&Undo, window, cx);
        if *state.read(cx).text() != *before {
            // Not one edit on top of `before` (an undo or redo bringing old text back, or a
            // change in several steps): leave it as it was.
            fh.dispatch_action(&Redo, window, cx);
            if *state.read(cx).text() != fin {
                log::warn!("line endings: redo did not restore the edit");
            }
            return false;
        }
        let (s, ea, eb) = crate::vim::diff(before, &fin);
        let fin_s = fin.to_string();
        let new = nl.convert(&fin_s[s..eb]).into_owned();
        let sels: Vec<(Range<usize>, bool)> = sels
            .into_iter()
            .map(|(r, rev)| {
                (
                    map_offset(r.start, s, eb, &fin_s, nl)..map_offset(r.end, s, eb, &fin_s, nl),
                    rev,
                )
            })
            .collect();
        state.update(cx, |st: &mut EditorState, cx| {
            st.set_selected_range(s..ea, cx);
            st.replace(new, window, cx);
            st.set_selections(sels, cx);
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::map_offset;

    use ide_doc::LineEnding;

    #[test]
    fn offsets_move_with_the_added_carriage_returns() {
        // `ab\nc\nd` with `\nc\n` (bytes 2..5) inserted, converted to CRLF.
        let fin = "ab\nc\nd";
        let nl = LineEnding::CrLf;
        assert_eq!(map_offset(1, 2, 5, fin, nl), 1);
        assert_eq!(map_offset(2, 2, 5, fin, nl), 2);
        // Just after the first `\n`: one `\r` added before it.
        assert_eq!(map_offset(3, 2, 5, fin, nl), 4);
        assert_eq!(map_offset(5, 2, 5, fin, nl), 7);
        assert_eq!(map_offset(6, 2, 5, fin, nl), 8);
        // LF: a removed `\r` pulls later offsets back.
        let fin = "a\r\nb";
        assert_eq!(map_offset(3, 1, 3, fin, LineEnding::Lf), 2);
        assert_eq!(map_offset(4, 1, 3, fin, LineEnding::Lf), 3);
    }
}
