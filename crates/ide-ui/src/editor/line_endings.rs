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
    ev.edits()
        .iter()
        .any(|(e, after)| inserted_break_to_convert(nl, e.start_byte, e.new_end_byte, after))
}

/// [`needs_converting`] for one edit that put `start..new_end` of `after` in.
pub(crate) fn inserted_break_to_convert(
    nl: LineEnding,
    start: usize,
    new_end: usize,
    after: &Rope,
) -> bool {
    if new_end <= start {
        return false;
    }
    // One byte either side, widened to whole characters: ropey's byte slices panic inside
    // a character (typing next to `é`). A neighbour's last byte is never `\r`.
    let from = after.floor_char_boundary(start.saturating_sub(1));
    let to = after.ceil_char_boundary((new_end + 1).min(after.len()));
    let slice = after.slice(from..to);
    // Typing: one chunk, no line break (the common case).
    if slice.chunks().all(|c| !c.as_bytes().contains(&b'\n')) {
        return false;
    }
    let s = slice.to_string();
    // Only breaks whose `\n` was inserted count.
    let inner = start - from;
    let b = s.as_bytes();
    (inner..inner + (new_end - start)).any(|i| {
        b[i] == b'\n'
            && match nl {
                LineEnding::CrLf => i == 0 || b[i - 1] != b'\r',
                LineEnding::Lf => i > inner && b[i - 1] == b'\r',
            }
    })
}

/// What the line-ending check does after an edit turned `before` into `fin`: `fin[s..eb]`
/// (which replaced `before[s..ea]`) becomes `text`, its line breaks in the file's ending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Conversion {
    pub s: usize,
    pub ea: usize,
    pub eb: usize,
    pub text: String,
}

/// The span of `fin` to convert to `nl` after an edit from `before`, or `None` when its
/// line breaks are already `nl`'s.
///
/// The span starts as the diff's (the common prefix and suffix trimmed), then widens so the
/// trimming can't hide a line break the edit made (hardening R, ADR 1192):
/// - **the suffix took an inserted `\n`**: pasting `c\n` over `a\r\n` diffs as `a\r` → `c`,
///   with the `\n` common. In `before` that `\n` closed a CRLF and in `fin` it is bare, so
///   it is the edit's and goes into the span (CRLF files). In an LF file the mirror case is a
///   `\r` the edit put before a common `\n`.
/// - **the prefix took the `\r` of a pair the edit completed**: a `\n` typed after a lone
///   `\r` makes a CRLF, which converting `\n` alone would turn into `\r\r\n`.
pub(crate) fn conversion(before: &Rope, fin: &Rope, nl: LineEnding) -> Option<Conversion> {
    let (mut s, mut ea, mut eb) = crate::vim::diff(before, fin);
    let byte = |r: &Rope, i: usize| (i < r.len()).then(|| r.byte(i));
    if byte(fin, eb) == Some(b'\n') && eb > s {
        let cr_before = ea > 0 && byte(before, ea - 1) == Some(b'\r');
        let cr_fin = byte(fin, eb - 1) == Some(b'\r');
        let took = match nl {
            // The `\r` before it was replaced (an insertion between `\r` and `\n` is not
            // the edit's break).
            LineEnding::CrLf => ea > s && !cr_fin && cr_before,
            LineEnding::Lf => cr_fin && !cr_before,
        };
        if took {
            ea += 1;
            eb += 1;
        }
    }
    if nl == LineEnding::CrLf
        && s > 0
        && s < eb
        && byte(fin, s) == Some(b'\n')
        && byte(fin, s - 1) == Some(b'\r')
    {
        s -= 1;
    }
    let span = fin.slice(s..eb).to_string();
    match nl.convert(&span) {
        std::borrow::Cow::Borrowed(_) => None,
        std::borrow::Cow::Owned(text) => Some(Conversion { s, ea, eb, text }),
    }
}

impl Conversion {
    /// The edit to make to `before`: `before[s..ea]` becomes `text`. A pure insertion that
    /// starts with a line break where `before` has one too is made after that break instead
    /// (the same text either way): its undo then leaves the caret at the start of the line
    /// after, as on LF text, where the diff's prefix takes the `\n` (`o` then `.` then `u`;
    /// hardening U, ADR 1222).
    pub fn replacement(&self, before: &Rope, nl: LineEnding) -> (Range<usize>, String) {
        let brk = nl.as_str();
        let n = brk.len();
        // Byte reads: a slice of the rope would panic inside a character.
        let after_break = self.s + n <= before.len()
            && brk
                .bytes()
                .enumerate()
                .all(|(i, b)| before.byte(self.s + i) == b);
        if self.ea == self.s && self.text.starts_with(brk) && after_break {
            let at = self.s + n;
            (at..at, format!("{}{brk}", &self.text[n..]))
        } else {
            (self.s..self.ea, self.text.clone())
        }
    }
}

/// The line breaks converting `span` (which starts at offset `s`) to `nl` fixes, one at a
/// time: for CRLF the offset of each bare `\n`, where a `\r` goes in, and for LF the offset
/// of each `\r` of a `\r\n`, which goes; each offset as it is once the ones before it are
/// fixed. Applied in turn they give `nl.convert(span)` (ADR 1222).
pub(crate) fn conversion_fixes(span: &str, s: usize, nl: LineEnding) -> Vec<usize> {
    let b = span.as_bytes();
    let breaks = (0..b.len()).filter(|&i| b[i] == b'\n');
    match nl {
        LineEnding::CrLf => breaks
            .filter(|&i| i == 0 || b[i - 1] != b'\r')
            .enumerate()
            .map(|(n, i)| s + i + n)
            .collect(),
        LineEnding::Lf => breaks
            .filter(|&i| i > 0 && b[i - 1] == b'\r')
            .enumerate()
            .map(|(n, i)| s + i - 1 - n)
            .collect(),
    }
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
        // Nothing to convert once diffed (an edit putting back the same text in a file of
        // mixed endings): nothing to undo. Undoing and redoing such an edit brought its redo
        // back here without end, and the window froze (hardening U, ADR 1223).
        let Some(Conversion {
            s,
            ea,
            eb,
            text: new,
        }) = conversion(before, &fin, nl)
        else {
            return false;
        };
        let sels = state.read(cx).selections();
        let fh = state.read(cx).focus_handle(cx);
        fh.dispatch_action(&Undo, window, cx);
        let undone = state.read(cx).text().clone();
        if undone != *before {
            // Not one edit on top of `before` (an undo or redo bringing old text back, or a
            // change in several steps): leave it as it was. When nothing was undone (no older
            // step), nothing is redone either: a redo would make the change an undo had just
            // taken back (hardening U, ADR 1223).
            if undone != fin {
                fh.dispatch_action(&Redo, window, cx);
                if *state.read(cx).text() == fin {
                    self.vim_line_endings_fixed(&state, &[], true, 2, cx);
                } else {
                    log::warn!("line endings: redo did not restore the edit");
                }
            }
            return false;
        }
        let fin_s = fin.to_string();
        let fixes = conversion_fixes(&fin_s[s..eb], s, nl);
        let sels: Vec<(Range<usize>, bool)> = sels
            .into_iter()
            .map(|(r, rev)| {
                (
                    map_offset(r.start, s, eb, &fin_s, nl)..map_offset(r.end, s, eb, &fin_s, nl),
                    rev,
                )
            })
            .collect();
        let (range, new) = Conversion {
            s,
            ea,
            eb,
            text: new,
        }
        .replacement(before, nl);
        state.update(cx, |st: &mut EditorState, cx| {
            st.set_selected_range(range, cx);
            st.replace(new, window, cx);
            st.set_selections(sels, cx);
        });
        self.vim_line_endings_fixed(&state, &fixes, nl == LineEnding::CrLf, 2, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{conversion, conversion_fixes, inserted_break_to_convert, map_offset};

    use ide_doc::Rope;

    use ide_doc::LineEnding;

    /// Hardening R (ADR 1192): the span to convert covers every line break the edit made,
    /// also one the diff's common suffix or prefix took.
    #[test]
    fn the_converted_span_covers_every_break_the_edit_made() {
        let cases: &[(&str, &str, LineEnding, &str)] = &[
            // (before, after the edit, the file's ending, after the check)
            ("a\r\nb\r\n", "c\nb\r\n", LineEnding::CrLf, "c\r\nb\r\n"),
            ("a\r\nb\r\nz", "c\nb\nz", LineEnding::CrLf, "c\r\nb\r\nz"),
            (
                "  end\r\nend",
                "    end\nend",
                LineEnding::CrLf,
                "    end\r\nend",
            ),
            ("ab", "a\nb", LineEnding::CrLf, "a\r\nb"),
            ("a\rb", "a\r\nc\nb", LineEnding::CrLf, "a\r\nc\r\nb"),
            ("a\nb", "c\r\nb", LineEnding::Lf, "c\nb"),
            ("a\nb", "a\r\nx\r\nb", LineEnding::Lf, "a\nx\nb"),
            // A mixed file's own bare line below the edit stays bare.
            (
                "a\r\nb\nc",
                "x\ny\r\nb\nc",
                LineEnding::CrLf,
                "x\r\ny\r\nb\nc",
            ),
        ];
        for &(before, fin, nl, want) in cases {
            let r = Rope::from_str(before);
            let f = Rope::from_str(fin);
            let got = match conversion(&r, &f, nl) {
                Some(c) => format!("{}{}{}", &before[..c.s], c.text, &before[c.ea..]),
                None => fin.to_owned(),
            };
            assert_eq!(got, want, "{before:?} -> {fin:?}");
            if let Some(c) = conversion(&r, &f, nl) {
                assert_eq!(&fin[..c.s], &before[..c.s]);
                assert_eq!(&fin[c.eb..], &before[c.ea..]);
            }
        }
        assert_eq!(
            conversion(
                &Rope::from_str("a\r\nb"),
                &Rope::from_str("a\r\nxb"),
                LineEnding::CrLf
            ),
            None
        );
    }

    /// Hardening U (ADR 1222): the breaks a conversion fixes, one at a time, give the
    /// converted text when applied in turn.
    #[test]
    fn conversion_fixes_applied_in_turn_give_the_conversion() {
        let cases: &[(&str, LineEnding)] = &[
            ("a\nb\nc", LineEnding::CrLf),
            ("\n\n", LineEnding::CrLf),
            ("a\r\nb\nc\r\n\n", LineEnding::CrLf),
            ("é\n漢\n", LineEnding::CrLf),
            ("a\r\nb\r\n", LineEnding::Lf),
            ("\r\n\r\nx\n", LineEnding::Lf),
            ("plain", LineEnding::CrLf),
        ];
        for &(span, nl) in cases {
            let at = 3;
            let mut t = format!("xyz{span}");
            for o in conversion_fixes(span, at, nl) {
                match nl {
                    LineEnding::CrLf => {
                        assert_eq!(&t[o..o + 1], "\n", "{span:?}");
                        t.insert(o, '\r');
                    }
                    LineEnding::Lf => {
                        assert_eq!(&t[o..o + 2], "\r\n", "{span:?}");
                        t.remove(o);
                    }
                }
            }
            assert_eq!(t, format!("xyz{}", nl.convert(span)), "{span:?}");
        }
    }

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

    /// Typing next to a multi-byte character must not slice inside it (a review found
    /// ropey's byte slice panicking for "x" typed after `é`).
    #[test]
    fn edits_next_to_multi_byte_characters_are_checked_without_panicking() {
        let cases: &[(&str, usize, usize, bool, bool)] = &[
            // (text after the edit, start, new_end, converts for CRLF, converts for LF)
            ("éx", 2, 3, false, false),
            ("xé", 0, 1, false, false),
            ("é\n", 2, 3, true, false),
            ("\né", 0, 1, true, false),
            ("👍x👍", 4, 5, false, false),
            ("中\n文", 3, 4, true, false),
            ("é\r\n", 2, 4, false, true),
            ("é\r\n", 3, 4, false, false),
            ("a\r\nü", 1, 3, false, true),
        ];
        for &(text, start, end, crlf, lf) in cases {
            let r = Rope::from_str(text);
            assert_eq!(
                inserted_break_to_convert(LineEnding::CrLf, start, end, &r),
                crlf,
                "{text:?} CRLF"
            );
            assert_eq!(
                inserted_break_to_convert(LineEnding::Lf, start, end, &r),
                lf,
                "{text:?} LF"
            );
        }
    }
}
