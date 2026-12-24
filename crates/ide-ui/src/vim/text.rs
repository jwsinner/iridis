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

/// A grapheme cluster longer than this is cut there (no real text has one).
const GRAPHEME_WINDOW: usize = 128;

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

    fn ends_with_newline(&self) -> bool {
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

    /// The character at `b` (`None` at the end).
    pub fn char_at(&self, b: usize) -> Option<char> {
        (b < self.len()).then(|| self.rope.char(b))
    }

    /// The boundary after the character at `b`: after its whole grapheme cluster, so a
    /// letter and its combining marks, an emoji with its modifiers or a ZWJ sequence are
    /// one character, as Vim treats composing characters (`:help mbyte-combining`; VIM-11,
    /// ADR 1135). `\r` and `\n` stay characters of their own (ADR 1112).
    pub fn next(&self, b: usize) -> usize {
        let Some(c) = self.char_at(b) else {
            return self.len();
        };
        let n = b + c.len_utf8();
        // ASCII is never extended by an ASCII character: the common case is one look.
        if c == '\r' || c == '\n' || (c.is_ascii() && self.char_at(n).is_none_or(|d| d.is_ascii()))
        {
            return n;
        }
        let end = self.snap_forward((b + GRAPHEME_WINDOW).min(self.len()));
        let s = self.slice(b..end);
        let g = unicode_segmentation::UnicodeSegmentation::graphemes(s.as_str(), true)
            .next()
            .map_or(c.len_utf8(), str::len);
        // A grapheme never crosses a line break here.
        let g = s[..g].find(['\r', '\n']).map_or(g, |i| i.max(c.len_utf8()));
        b + g
    }

    /// The boundary before `b`: the start of the grapheme cluster that ends there.
    pub fn prev(&self, b: usize) -> usize {
        if b == 0 {
            return 0;
        }
        let b = b.min(self.len());
        let Some(p) = self.rope.chars_at(b).prev() else {
            return 0;
        };
        let pb = b - p.len_utf8();
        if p.is_ascii() {
            return pb;
        }
        let start = self.snap_back(b.saturating_sub(GRAPHEME_WINDOW));
        let s = self.slice(start..b);
        let last = unicode_segmentation::UnicodeSegmentation::graphemes(s.as_str(), true)
            .next_back()
            .map_or(p.len_utf8(), str::len);
        // Not back over a line break.
        let tail = &s[s.len() - last..];
        let last = tail
            .rfind(['\r', '\n'])
            .map_or(last, |i| (tail.len() - i - 1).max(p.len_utf8()));
        b - last
    }

    /// `b`, or the next character boundary after it.
    fn snap_forward(&self, mut b: usize) -> usize {
        while b < self.len() && !self.rope.is_char_boundary(b) {
            b += 1;
        }
        b
    }

    /// `b`, or the character boundary before it.
    fn snap_back(&self, mut b: usize) -> usize {
        while b > 0 && !self.rope.is_char_boundary(b) {
            b -= 1;
        }
        b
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

    /// The character column of `b` on its line.
    pub fn col(&self, b: usize) -> usize {
        let l = self.line_of(b);
        let s = self.line_start(l);
        self.rope.slice(s..b.min(self.len())).chars().count()
    }

    /// The byte at character column `col` of line `l`, clamped to the line's end.
    pub fn at_col(&self, l: usize, col: usize) -> usize {
        let (s, e) = (self.line_start(l), self.line_end(l));
        let mut b = s;
        for (i, c) in self.rope.slice(s..e).chars().enumerate() {
            if i == col {
                return b;
            }
            b += c.len_utf8();
        }
        e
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
        assert_eq!(t.next(4), 5, "\\r alone");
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
}
