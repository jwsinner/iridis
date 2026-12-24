//! Text access for the Vim engine: lines, characters and character classes over the
//! editor's rope (ropey 2, byte offsets, `\n` line breaks).
//!
//! Vim's idea of lines: a final line break ends the last line, it does not start an empty
//! one, so `"a\nb\n"` has two lines. An empty buffer has one empty line.

use std::ops::Range;

use ide_doc::Rope;
use ide_doc::ropey::LineType;

const LT: LineType = LineType::LF;

/// How wide the editor draws a tab (gpui-base's `TabSize` default, which Iridis keeps).
pub const TAB_WIDTH: usize = 2;

/// A read-only view of the text with Vim's line rules.
#[derive(Clone, Copy)]
pub struct Text<'a> {
    pub rope: &'a Rope,
}

/// A character's class for word motions (`:help word`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Blank,
    /// End of line (an empty line is a word of its own).
    Eol,
    Word,
    Punct,
}

impl<'a> Text<'a> {
    pub fn new(rope: &'a Rope) -> Self {
        Self { rope }
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len() == 0
    }

    pub fn len(&self) -> usize {
        self.rope.len()
    }

    /// The number of lines (at least one).
    pub fn line_count(&self) -> usize {
        let n = self.rope.len_lines(LT);
        if n > 1 && self.ends_with_newline() {
            n - 1
        } else {
            n
        }
    }

    /// Whether the text ends with a line break (its last byte is `\n`).
    pub fn ends_with_newline(&self) -> bool {
        let len = self.rope.len();
        len > 0 && self.rope.byte(len - 1) == b'\n'
    }

    pub fn last_line(&self) -> usize {
        self.line_count() - 1
    }

    /// The line `b` is on.
    pub fn line_of(&self, b: usize) -> usize {
        let b = b.min(self.len());
        self.rope.byte_to_line_idx(b, LT).min(self.last_line())
    }

    /// The first byte of line `l` (clamped to the last line).
    pub fn line_start(&self, l: usize) -> usize {
        let l = l.min(self.last_line());
        self.rope.line_to_byte_idx(l, LT)
    }

    /// The end of line `l`, before its line break: before the `\r` of a CRLF pair too, so
    /// `$`, `A`, `x`, `J` and the rest never take the `\r` for text (VIM-05, ADR 1112).
    pub fn line_end(&self, l: usize) -> usize {
        let l = l.min(self.last_line());
        if l + 1 < self.rope.len_lines(LT) {
            let nl = self.rope.line_to_byte_idx(l + 1, LT) - 1;
            if nl > self.rope.line_to_byte_idx(l, LT) && self.rope.byte(nl - 1) == b'\r' {
                nl - 1
            } else {
                nl
            }
        } else {
            self.len()
        }
    }

    /// The end of line `l` including its line break (the next line's start, or the end).
    pub fn line_end_incl(&self, l: usize) -> usize {
        let l = l.min(self.last_line());
        if l + 1 < self.rope.len_lines(LT) {
            self.rope.line_to_byte_idx(l + 1, LT)
        } else {
            self.len()
        }
    }

    /// Whether line `l` is empty.
    pub fn line_empty(&self, l: usize) -> bool {
        self.line_start(l) == self.line_end(l)
    }

    /// The last character of line `l` (its start when the line is empty): where a normal
    /// mode cursor may go at most.
    pub fn last_char(&self, l: usize) -> usize {
        let (s, e) = (self.line_start(l), self.line_end(l));
        if e > s { self.prev(e) } else { s }
    }

    /// Whether `b` is at a line break: a `\n`, or the `\r` of a CRLF pair (ADR 1112).
    pub fn at_line_break(&self, b: usize) -> bool {
        match self.char_at(b) {
            Some('\n') => true,
            Some('\r') => self.char_at(b + 1) == Some('\n'),
            _ => false,
        }
    }

    /// The character at `b` (`None` at the end). `b` is a character boundary; one inside a
    /// character (an engine slip) reads the character it is in rather than panicking in
    /// the app, and fails the tests (`debug_assert`).
    pub fn char_at(&self, b: usize) -> Option<char> {
        if b >= self.len() {
            return None;
        }
        let ok = self.rope.is_char_boundary(b);
        debug_assert!(ok, "char_at({b}) inside a character");
        let b = if ok {
            b
        } else {
            self.rope.floor_char_boundary(b)
        };
        Some(self.rope.char(b))
    }

    /// The boundary after the character at `b`: after its whole grapheme cluster (UAX #29,
    /// extended), so a letter and its combining marks, an emoji with its modifiers, a ZWJ
    /// sequence, a flag and a `\r\n` are one character each, as Vim treats composing
    /// characters (`:help mbyte-combining`; VIM-11, ADR 1135) and a CRLF as one line break
    /// (hardening R, ADR 1190). A lone `\r` and `\n` are characters of their own.
    pub fn next(&self, b: usize) -> usize {
        let Some(c) = self.char_at(b) else {
            return self.len();
        };
        let n = b + c.len_utf8();
        // ASCII is never extended by an ASCII character, except `\r` by `\n`: the common
        // case is one look.
        let after = self.char_at(n);
        if c == '\r' {
            return if after == Some('\n') { n + 1 } else { n };
        }
        if c.is_ascii() && after.is_none_or(|d| d.is_ascii()) {
            return n;
        }
        self.boundary_after(self.rope.floor_char_boundary(b))
    }

    /// The boundary before `b`: the start of the grapheme cluster that ends there (or that
    /// `b` is inside).
    pub fn prev(&self, b: usize) -> usize {
        if b == 0 {
            return 0;
        }
        let b = self.rope.floor_char_boundary(b.min(self.len()));
        let Some(p) = self.rope.chars_at(b).prev() else {
            return 0;
        };
        let pb = b - p.len_utf8();
        if p == '\n' {
            return if pb > 0 && self.rope.byte(pb - 1) == b'\r' {
                pb - 1
            } else {
                pb
            };
        }
        if p.is_ascii() && (pb == 0 || self.rope.byte(pb - 1).is_ascii()) {
            return pb;
        }
        self.boundary_before(b)
    }

    /// Whether `b` is a character boundary (or the end).
    pub fn is_char_boundary(&self, b: usize) -> bool {
        b <= self.len() && self.rope.is_char_boundary(b)
    }

    /// Whether `b` is a grapheme cluster boundary (never inside a character, a cluster or a
    /// `\r\n`): where a cursor may rest.
    pub fn is_boundary(&self, b: usize) -> bool {
        let len = self.len();
        if b == 0 || b >= len {
            return b <= len;
        }
        if !self.rope.is_char_boundary(b) {
            return false;
        }
        let (x, y) = (self.rope.byte(b - 1), self.rope.byte(b));
        if x.is_ascii() && y.is_ascii() {
            return !(x == b'\r' && y == b'\n');
        }
        use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
        let mut gc = GraphemeCursor::new(b, len, true);
        // The chunk holding the character at `b`; the rules ask for the text before it.
        let (chunk, start) = self.rope.chunk(b);
        loop {
            match gc.is_boundary(chunk, start) {
                Ok(yes) => return yes,
                Err(GraphemeIncomplete::PreContext(at)) => {
                    let (c, s) = self.rope.chunk(at - 1);
                    gc.provide_context(&c[..at - s], s);
                }
                Err(_) => return true,
            }
        }
    }

    /// `b`, or the start of the cluster it is inside: the nearest place a cursor may rest.
    pub fn snap(&self, b: usize) -> usize {
        // Inside a character: from its start, so the cluster it is in is the one found
        // (hardening AH, ADR 1358).
        let b = self.rope.floor_char_boundary(b.min(self.len()));
        if self.is_boundary(b) { b } else { self.prev(b) }
    }

    /// The next grapheme boundary after `b` (a char boundary), segmenting the rope's chunks
    /// with as much context as the rules need.
    fn boundary_after(&self, b: usize) -> usize {
        use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
        let len = self.len();
        let mut gc = GraphemeCursor::new(b, len, true);
        let (mut chunk, mut start) = self.rope.chunk(b);
        loop {
            match gc.next_boundary(chunk, start) {
                Ok(Some(n)) => return n,
                Ok(None) => return len,
                Err(GraphemeIncomplete::NextChunk) => {
                    let next = start + chunk.len();
                    if next >= len {
                        return len;
                    }
                    (chunk, start) = self.rope.chunk(next);
                }
                Err(GraphemeIncomplete::PreContext(at)) => {
                    let (c, s) = self.rope.chunk(at - 1);
                    gc.provide_context(&c[..at - s], s);
                }
                Err(_) => return self.char_after(b),
            }
        }
    }

    /// The grapheme boundary before `b` (a char boundary).
    fn boundary_before(&self, b: usize) -> usize {
        use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
        let len = self.len();
        let mut gc = GraphemeCursor::new(b, len, true);
        let (mut chunk, mut start) = self.rope.chunk(b.saturating_sub(1));
        loop {
            match gc.prev_boundary(chunk, start) {
                Ok(Some(p)) => return p,
                Ok(None) => return 0,
                Err(GraphemeIncomplete::PrevChunk) => {
                    if start == 0 {
                        return 0;
                    }
                    (chunk, start) = self.rope.chunk(start - 1);
                }
                Err(GraphemeIncomplete::PreContext(at)) => {
                    let (c, s) = self.rope.chunk(at - 1);
                    gc.provide_context(&c[..at - s], s);
                }
                Err(_) => return self.rope.floor_char_boundary(b.saturating_sub(1)),
            }
        }
    }

    /// The char boundary after the character at `b`.
    fn char_after(&self, b: usize) -> usize {
        self.char_at(b).map_or(self.len(), |c| b + c.len_utf8())
    }

    /// Where the cluster that ends a put starts, once `lo..hi` is replaced with `new`: the
    /// cursor "on the last character put" (`p`, `r`, `~`), and one back from the end of an
    /// insert. Only the cluster before `lo` and the one at `hi` are read, so a long line
    /// costs nothing extra (hardening R, ADR 1191).
    pub fn put_end(&self, lo: usize, hi: usize, new: &str) -> usize {
        use unicode_segmentation::GraphemeCursor;
        let (lo, hi) = (lo.min(self.len()), hi.min(self.len()));
        let from = self.prev(lo);
        let mut s = self.slice(from..lo);
        s.push_str(new);
        let caret = s.len();
        let after = self.next(hi);
        s.push_str(&self.slice(hi..after));
        let p = GraphemeCursor::new(caret, s.len(), true)
            .prev_boundary(&s, 0)
            .ok()
            .flatten()
            .unwrap_or(0);
        from + p
    }

    /// Insert mode's Esc: one character back from the caret at `lo + new.len()` after
    /// `lo..hi` became `new`, unless the caret is at a line's start (`:help i_<Esc>`).
    pub fn back_from_insert(&self, lo: usize, hi: usize, new: &str) -> usize {
        let caret = lo + new.len();
        let before = new.chars().next_back().or_else(|| {
            let lo = lo.min(self.len());
            self.rope.chars_at(lo).prev()
        });
        match before {
            None | Some('\n') => caret,
            Some(_) => self.put_end(lo, hi, new),
        }
    }

    /// The screen column of `b` on its line: the width of the characters before it, wide
    /// (CJK, most emoji) ones two cells, combining marks none, tabs to the next
    /// [`TAB_WIDTH`] stop. `j` and `k` keep it (`:help 'curswant'`; VIM-11, ADR 1135).
    pub fn vcol(&self, b: usize) -> usize {
        let l = self.line_of(b);
        let mut at = self.line_start(l);
        let b = b.min(self.line_end(l));
        let mut col = 0;
        while at < b {
            let n = self.next(at);
            col += self.cell_width(at, n, col);
            at = n;
        }
        col
    }

    /// The character of line `l` at screen column `vcol` (the one covering it when it is
    /// wide or a tab), or the line's end when the line is shorter.
    pub fn at_vcol(&self, l: usize, vcol: usize) -> usize {
        let (mut at, e) = (self.line_start(l), self.line_end(l));
        let mut col = 0;
        while at < e {
            let n = self.next(at);
            let w = self.cell_width(at, n, col);
            if vcol < col + w.max(1) {
                return at;
            }
            col += w;
            at = n;
        }
        e
    }

    /// The cells the character `at..n` takes at screen column `col`.
    fn cell_width(&self, at: usize, n: usize, col: usize) -> usize {
        match self.char_at(at) {
            Some('\t') => TAB_WIDTH - col % TAB_WIDTH,
            Some(c) if c.is_ascii() => 1,
            _ => unicode_width::UnicodeWidthStr::width(self.slice(at..n).as_str()),
        }
    }

    /// The first non-blank character of line `l` (the line end when it is all blank).
    pub fn first_non_blank(&self, l: usize) -> usize {
        let (s, e) = (self.line_start(l), self.line_end(l));
        let mut b = s;
        for c in self.rope.slice(s..e).chars() {
            if c != ' ' && c != '\t' {
                return b;
            }
            b += c.len_utf8();
        }
        e
    }

    /// The text of `r`.
    pub fn slice(&self, r: Range<usize>) -> String {
        let r = r.start.min(self.len())..r.end.min(self.len());
        let mut s = String::with_capacity(r.len());
        for c in self.rope.slice(r).chunks() {
            s.push_str(c);
        }
        s
    }

    /// Line `l` without its line break.
    pub fn line_text(&self, l: usize) -> String {
        self.slice(self.line_start(l)..self.line_end(l))
    }

    /// The character column of `b` on its line: the characters before it, a grapheme
    /// cluster counting as one (block visual mode, `|`, `.` of a selection; ADR 1191).
    pub fn col(&self, b: usize) -> usize {
        let l = self.line_of(b);
        let s = self.line_start(l);
        let b = self.snap(b.min(self.line_end(l)));
        if self.rope.slice(s..b).chunks().all(|c| c.is_ascii()) {
            return b - s;
        }
        let mut at = s;
        let mut n = 0;
        while at < b {
            at = self.next(at);
            n += 1;
        }
        n
    }

    /// The byte at character column `col` of line `l` (clusters counting as one), clamped
    /// to the line's end.
    pub fn at_col(&self, l: usize, col: usize) -> usize {
        let (s, e) = (self.line_start(l), self.line_end(l));
        let mut b = s;
        for _ in 0..col {
            if b >= e {
                return e;
            }
            b = self.next(b);
        }
        b.min(e)
    }

    /// The characters in `r` (clusters counting as one).
    pub fn clusters(&self, r: std::ops::Range<usize>) -> usize {
        let mut at = r.start;
        let mut n = 0;
        while at < r.end.min(self.len()) {
            at = self.next(at);
            n += 1;
        }
        n
    }

    /// The leading blanks of line `l`.
    pub fn indent(&self, l: usize) -> String {
        let s = self.line_start(l);
        self.slice(s..self.first_non_blank(l))
    }

    /// The class of the character at `b`, with `extra` counted as word characters
    /// (Elixir's `?` and `!`).
    pub fn class(&self, b: usize, extra: &str) -> Class {
        match self.char_at(b) {
            None | Some('\n') => Class::Eol,
            // A CRLF is one line break (ADR 1190).
            Some('\r') if self.char_at(b + 1) == Some('\n') => Class::Eol,
            Some(c) => class_of(c, extra),
        }
    }
}

/// A character's class (`\n` is end of line).
pub fn class_of(c: char, extra: &str) -> Class {
    if c == '\n' {
        Class::Eol
    } else if c == ' ' || c == '\t' || c == '\r' {
        Class::Blank
    } else if c.is_alphanumeric() || c == '_' || extra.contains(c) {
        Class::Word
    } else {
        Class::Punct
    }
}

/// The characters of `s` (grapheme clusters counting as one).
pub fn str_clusters(s: &str) -> usize {
    if s.is_ascii() && !s.contains("\r\n") {
        return s.len();
    }
    unicode_segmentation::UnicodeSegmentation::graphemes(s, true).count()
}

/// The byte offset after the first `n` characters of `s` (clusters counting as one), or
/// its length when it is shorter.
pub fn str_at_cluster(s: &str, n: usize) -> usize {
    unicode_segmentation::UnicodeSegmentation::grapheme_indices(s, true)
        .nth(n)
        .map_or(s.len(), |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::Text;
    use ide_doc::Rope;

    #[test]
    fn vim_line_rules() {
        let r = Rope::from_str("ab\ncd\n");
        let t = Text::new(&r);
        assert_eq!(t.line_count(), 2);
        assert_eq!(
            (t.line_start(1), t.line_end(1), t.line_end_incl(1)),
            (3, 5, 6)
        );
        assert_eq!(t.last_char(1), 4);
        assert_eq!(t.line_of(6), 1);
        let e = Rope::from_str("");
        assert_eq!(Text::new(&e).line_count(), 1);
        let r = Rope::from_str("  x é\n\n");
        let t = Text::new(&r);
        assert_eq!(t.first_non_blank(0), 2);
        assert_eq!(t.next(4), 6);
        assert_eq!(t.prev(6), 4);
        assert!(t.line_empty(1));
        assert_eq!(t.col(4), 4);
        assert_eq!(t.at_col(0, 4), 4);
    }

    /// VIM-11 (ADR 1135): grapheme clusters are one character, line breaks stay apart.
    #[test]
    fn graphemes_and_screen_columns() {
        let r = Rope::from_str("e\u{301}x\r\n👍🏽漢\tz");
        let t = Text::new(&r);
        assert_eq!(t.next(0), 3, "e and its combining acute");
        assert_eq!(t.prev(3), 0);
        assert_eq!(t.next(4), 6, "\\r\\n is one line break (ADR 1190)");
        assert_eq!(t.prev(6), 4);
        assert!(
            !t.is_boundary(5) && t.snap(5) == 4,
            "never between \\r and \\n"
        );
        assert!(
            !t.is_boundary(1) && t.snap(1) == 0,
            "never before a combining mark"
        );
        let thumb = 6;
        assert_eq!(t.next(thumb), thumb + 8, "the emoji and its skin tone");
        assert_eq!(t.prev(thumb + 8), thumb);
        assert_eq!(t.vcol(thumb + 8), 2, "an emoji is two cells");
        assert_eq!(t.vcol(thumb + 11), 4, "a CJK character is two cells");
        assert_eq!(t.vcol(thumb + 12), 6, "a tab to the next stop");
        assert_eq!(
            t.at_vcol(1, 3),
            thumb + 8,
            "column 3 is in the CJK character"
        );
        assert_eq!(t.at_vcol(1, 9), t.line_end(1));
        let r = Rope::from_str("👨\u{200d}👩\u{200d}👧x");
        let t = Text::new(&r);
        assert_eq!(t.next(0), r.len() - 1, "a ZWJ family is one");
    }

    /// Hardening R (ADR 1190): boundaries are UAX #29's exactly, however long the cluster
    /// and wherever the rope's chunks end; lone CRs stay characters of their own.
    #[test]
    fn exact_boundaries_across_chunks_and_long_clusters() {
        use unicode_segmentation::UnicodeSegmentation;
        let long: String = std::iter::once('e')
            .chain(std::iter::repeat_n('\u{301}', 300))
            .collect();
        let flags = "🇩🇪".repeat(40) + "🇫";
        let texts = [
            format!("a{long}b\r\n{long}"),
            format!("x{flags}y\r\rz\r\n\n"),
            "a\rb\r\nc\n\rd".to_owned(),
            format!("{}{long}", "ab ".repeat(2000)),
        ];
        for text in &texts {
            let r = Rope::from_str(text);
            let t = Text::new(&r);
            let want: Vec<usize> = text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain(std::iter::once(text.len()))
                .collect();
            for w in want.windows(2) {
                assert_eq!(t.next(w[0]), w[1], "next({}) in {:?}", w[0], &text[..20]);
                assert_eq!(t.prev(w[1]), w[0], "prev({})", w[1]);
            }
            for (i, _) in text.char_indices() {
                assert_eq!(t.is_boundary(i), want.contains(&i), "is_boundary({i})");
                assert!(want.contains(&t.snap(i)));
            }
        }
    }
}
