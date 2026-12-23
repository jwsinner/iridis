//! Cursor motions (`:help motion.txt`, as a behavioural spec): where each one lands and
//! whether an operator over it is exclusive, inclusive or linewise.
//!
//! Every function takes the text and a byte offset on a character boundary and returns a
//! byte offset on a character boundary. Counts are applied by the caller unless the motion
//! gives the count a meaning of its own (`G`, `|`, `f`).

use super::text::{Class, Text, class_of};

/// How an operator treats the text between the cursor and a motion's target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    /// Up to, not including, the target.
    Exclusive,
    /// Up to and including the target's character.
    Inclusive,
    /// Whole lines.
    Linewise,
}

/// A motion's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub pos: usize,
    pub kind: MotionKind,
    /// A jump: it sets the `'` mark and goes on the jump list.
    pub jump: bool,
}

impl Target {
    pub fn excl(pos: usize) -> Self {
        Self {
            pos,
            kind: MotionKind::Exclusive,
            jump: false,
        }
    }
    pub fn incl(pos: usize) -> Self {
        Self {
            pos,
            kind: MotionKind::Inclusive,
            jump: false,
        }
    }
    pub fn line(pos: usize) -> Self {
        Self {
            pos,
            kind: MotionKind::Linewise,
            jump: false,
        }
    }
    pub fn jump(mut self) -> Self {
        self.jump = true;
        self
    }
}

/// The class used by word motions: for WORDs (`big`) every non-blank is one class.
fn cls(t: &Text, b: usize, big: bool, extra: &str) -> Class {
    match t.class(b, extra) {
        Class::Punct if big => Class::Word,
        c => c,
    }
}

/// Whether `b` is the start of an empty line.
fn empty_line_at(t: &Text, b: usize) -> bool {
    t.char_at(b) == Some('\n') && (b == 0 || t.char_at(b - 1) == Some('\n'))
}

/// `w` / `W`: the start of the next word. An empty line counts as a word.
pub fn word_forward(t: &Text, p: usize, big: bool, extra: &str) -> usize {
    let len = t.len();
    if p >= len {
        return len;
    }
    let c0 = cls(t, p, big, extra);
    let mut b = p;
    if matches!(c0, Class::Word | Class::Punct) {
        while b < len && cls(t, b, big, extra) == c0 {
            b = t.next(b);
        }
    } else if c0 == Class::Eol {
        b = t.next(b);
        if empty_line_at(t, b) {
            return b;
        }
    }
    loop {
        if b >= len {
            return len;
        }
        match cls(t, b, big, extra) {
            Class::Blank => b = t.next(b),
            Class::Eol => {
                b = t.next(b);
                if empty_line_at(t, b) {
                    return b;
                }
            }
            _ => return b,
        }
    }
}

/// `e` / `E`: the end of the word (the next one if already at an end). Inclusive.
pub fn word_end(t: &Text, p: usize, big: bool, extra: &str) -> usize {
    let len = t.len();
    let mut b = t.next(p);
    while b < len && matches!(cls(t, b, big, extra), Class::Blank | Class::Eol) {
        b = t.next(b);
    }
    if b >= len {
        return t.prev(len).max(p.min(len));
    }
    let c = cls(t, b, big, extra);
    loop {
        let n = t.next(b);
        if n >= len || cls(t, n, big, extra) != c {
            return b;
        }
        b = n;
    }
}

/// `b` / `B`: the start of the word (the previous one if already at a start). An empty line
/// counts as a word.
pub fn word_back(t: &Text, p: usize, big: bool, extra: &str) -> usize {
    if p == 0 {
        return 0;
    }
    let mut b = t.prev(p);
    loop {
        match cls(t, b, big, extra) {
            Class::Blank => {}
            Class::Eol => {
                if empty_line_at(t, b) && b != p {
                    return b;
                }
            }
            _ => break,
        }
        if b == 0 {
            return 0;
        }
        b = t.prev(b);
    }
    let c = cls(t, b, big, extra);
    while b > 0 {
        let q = t.prev(b);
        if cls(t, q, big, extra) != c {
            break;
        }
        b = q;
    }
    b
}

/// `ge` / `gE`: the end of the previous word. Inclusive.
pub fn word_end_back(t: &Text, p: usize, big: bool, extra: &str) -> usize {
    let c0 = cls(t, p, big, extra);
    let mut b = p;
    if matches!(c0, Class::Word | Class::Punct) {
        while b > 0 && cls(t, t.prev(b), big, extra) == c0 {
            b = t.prev(b);
        }
    }
    if b == 0 {
        return 0;
    }
    b = t.prev(b);
    loop {
        match cls(t, b, big, extra) {
            Class::Blank => {}
            Class::Eol => {
                if empty_line_at(t, b) {
                    return b;
                }
            }
            _ => return b,
        }
        if b == 0 {
            return 0;
        }
        b = t.prev(b);
    }
}

/// `}`: the next empty line after the paragraph (or the end of the text). Exclusive.
pub fn paragraph_forward(t: &Text, p: usize) -> usize {
    let mut l = t.line_of(p);
    let last = t.last_line();
    while l < last && t.line_empty(l) {
        l += 1;
    }
    while l < last {
        l += 1;
        if t.line_empty(l) {
            return t.line_start(l);
        }
    }
    t.last_char(last).max(t.line_end(last))
}

/// `{`: the previous empty line before the paragraph (or the start). Exclusive.
pub fn paragraph_back(t: &Text, p: usize) -> usize {
    let mut l = t.line_of(p);
    while l > 0 && t.line_empty(l) {
        l -= 1;
    }
    while l > 0 {
        l -= 1;
        if t.line_empty(l) {
            return t.line_start(l);
        }
    }
    0
}

/// `f` `t` `F` `T`: the `count`th `c` on the line. `till` stops one character short.
/// `skip_adjacent`: a repeated `t` (`;`) does not stay put on the character next to it.
pub fn find_char(
    t: &Text,
    p: usize,
    c: char,
    back: bool,
    till: bool,
    count: usize,
    skip_adjacent: bool,
) -> Option<usize> {
    let l = t.line_of(p);
    let (s, e) = (t.line_start(l), t.line_end(l));
    let mut b = p;
    let mut found = 0;
    if !back {
        let mut start = t.next(b);
        if till && skip_adjacent && t.char_at(start) == Some(c) {
            start = t.next(start);
        }
        b = start;
        while b < e {
            if t.char_at(b) == Some(c) {
                found += 1;
                if found == count {
                    return Some(if till { t.prev(b) } else { b });
                }
            }
            b = t.next(b);
        }
    } else {
        if b <= s {
            return None;
        }
        b = t.prev(b);
        if till && skip_adjacent && t.char_at(b) == Some(c) && b > s {
            b = t.prev(b);
        }
        loop {
            if t.char_at(b) == Some(c) {
                found += 1;
                if found == count {
                    return Some(if till { t.next(b) } else { b });
                }
            }
            if b <= s {
                break;
            }
            b = t.prev(b);
        }
    }
    None
}

/// The bracket pairs `%` knows without a syntax tree.
const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// `%` without a syntax tree: the first bracket at or after `p` on its line, then its
/// partner (nesting counted; strings are not skipped).
pub fn match_bracket(t: &Text, p: usize) -> Option<usize> {
    let l = t.line_of(p);
    let e = t.line_end(l);
    let mut b = p;
    while b < e {
        let c = t.char_at(b)?;
        if let Some(&(o, cl)) = PAIRS.iter().find(|(o, cl)| *o == c || *cl == c) {
            return if c == o {
                scan_pair(t, b, o, cl, false)
            } else {
                scan_pair(t, b, o, cl, true)
            };
        }
        b = t.next(b);
    }
    None
}

/// From the bracket at `b`, its partner.
fn scan_pair(t: &Text, b: usize, open: char, close: char, back: bool) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = b;
    loop {
        let c = t.char_at(i)?;
        if c == open {
            if back {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            } else {
                depth += 1;
            }
        } else if c == close {
            if back {
                depth += 1;
            } else {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        if back {
            if i == 0 {
                return None;
            }
            i = t.prev(i);
        } else {
            i = t.next(i);
            if i >= t.len() {
                return None;
            }
        }
    }
}

/// The character class of `c` with Elixir's word characters (`?`, `!`).
pub fn is_word_char(c: char, extra: &str) -> bool {
    class_of(c, extra) == Class::Word
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_doc::Rope;

    fn t(s: &str) -> Rope {
        Rope::from_str(s)
    }

    #[test]
    fn words() {
        let r = t("foo.bar  baz\n\nqux");
        let x = Text::new(&r);
        assert_eq!(word_forward(&x, 0, false, ""), 3);
        assert_eq!(word_forward(&x, 3, false, ""), 4);
        assert_eq!(word_forward(&x, 0, true, ""), 9);
        assert_eq!(word_forward(&x, 9, false, ""), 13, "empty line is a word");
        assert_eq!(word_forward(&x, 13, false, ""), 14);
        assert_eq!(word_end(&x, 0, false, ""), 2);
        assert_eq!(word_end(&x, 2, false, ""), 3);
        assert_eq!(word_back(&x, 14, false, ""), 13);
        assert_eq!(word_back(&x, 13, false, ""), 9);
        assert_eq!(word_back(&x, 9, false, ""), 4);
        assert_eq!(word_end_back(&x, 9, false, ""), 6);
    }

    #[test]
    fn find_and_brackets() {
        let r = t("a(b, c(d)) x");
        let x = Text::new(&r);
        assert_eq!(find_char(&x, 0, 'c', false, false, 1, false), Some(5));
        assert_eq!(find_char(&x, 0, 'c', false, true, 1, false), Some(4));
        assert_eq!(find_char(&x, 11, '(', true, false, 2, false), Some(1));
        assert_eq!(match_bracket(&x, 0), Some(9));
        assert_eq!(match_bracket(&x, 9), Some(1));
    }
}
