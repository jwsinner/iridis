//! Text objects (`:help text-objects`, as a behavioural spec): words, paragraphs,
//! brackets, quotes, tags, and Elixir's `do … end` blocks (`ie`/`ae`, ADR 0675).
//!
//! `ie`/`ae` take the blocks from the syntax tree when the editor has one
//! ([`Syntax::blocks_at`], tree-sitter through ide-index) and fall back to a keyword scan
//! otherwise (another language, or a first-screen parse still running).

use std::ops::Range;

use super::text::{Class, Text};

/// A text object's extent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Obj {
    pub range: Range<usize>,
    /// Whole lines (`ip`, a multi-line `i{`, `ae` over whole lines).
    pub linewise: bool,
}

/// A `do … end` (or `fn … end`) block: the whole expression and its inside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// From the call (`def foo(x)`) to the end of `end`.
    pub outer: Range<usize>,
    /// After `do` (or `fn`) up to the start of `end`.
    pub inner: Range<usize>,
}

/// What the editor knows about the syntax (the Elixir parse), for `%`, `ie` and `ae`.
pub trait Syntax {
    /// The delimiter pair at `byte` (`(`…`)`, `do`…`end`), as ide-index's `matching_pair`.
    fn matching_pair(&self, byte: usize) -> Option<(Range<usize>, Range<usize>)>;
    /// The blocks around `byte`, innermost first.
    fn blocks_at(&self, byte: usize) -> Vec<Block>;
}

/// Which object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word { big: bool },
    Paragraph,
    Pair(char, char),
    Quote(char),
    Tag,
    Block,
}

impl Kind {
    /// The object for the key after `i`/`a`.
    pub fn from_key(c: char) -> Option<Kind> {
        Some(match c {
            'w' => Kind::Word { big: false },
            'W' => Kind::Word { big: true },
            'p' => Kind::Paragraph,
            '(' | ')' | 'b' => Kind::Pair('(', ')'),
            '[' | ']' => Kind::Pair('[', ']'),
            '{' | '}' | 'B' => Kind::Pair('{', '}'),
            '<' | '>' => Kind::Pair('<', '>'),
            '"' | '\'' | '`' => Kind::Quote(c),
            't' => Kind::Tag,
            'e' => Kind::Block,
            _ => return None,
        })
    }
}

/// The object `kind` around `p`; `around` is `a…`, otherwise `i…`.
pub fn select(
    t: &Text,
    p: usize,
    kind: Kind,
    around: bool,
    count: usize,
    extra: &str,
    syntax: Option<&dyn Syntax>,
) -> Option<Obj> {
    let count = count.max(1);
    match kind {
        Kind::Word { big } => word(t, p, big, around, count, extra),
        Kind::Paragraph => paragraph(t, p, around, count),
        Kind::Pair(o, c) => pair(t, p, o, c, around, count),
        Kind::Quote(q) => quote(t, p, q, around),
        Kind::Tag => tag(t, p, around, count),
        Kind::Block => {
            // The parse's blocks; the keyword scanner when there is none (or it is stale).
            let blocks = syntax
                .map(|s| s.blocks_at(p))
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| blocks_by_keywords(t, p));
            let b = blocks.get(count - 1)?;
            Some(block_obj(t, b, around))
        }
    }
}

fn wcls(t: &Text, b: usize, big: bool, extra: &str) -> Class {
    match t.class(b, extra) {
        Class::Punct if big => Class::Word,
        c => c,
    }
}

/// `iw` `aw` `iW` `aW`.
fn word(t: &Text, p: usize, big: bool, around: bool, count: usize, extra: &str) -> Option<Obj> {
    let l = t.line_of(p);
    let (ls, le) = (t.line_start(l), t.line_end(l));
    if ls == le {
        return Some(Obj {
            range: ls..ls,
            linewise: false,
        });
    }
    let p = p.min(t.last_char(l));
    // The run of one class around p.
    let run = |b: usize| -> Range<usize> {
        let c = wcls(t, b, big, extra);
        let mut s = b;
        while s > ls && wcls(t, t.prev(s), big, extra) == c {
            s = t.prev(s);
        }
        let mut e = t.next(b);
        while e < le && wcls(t, e, big, extra) == c {
            e = t.next(e);
        }
        s..e
    };
    let first = run(p);
    let on_blank = wcls(t, p, big, extra) == Class::Blank;
    let mut start = first.start;
    let mut end = first.end;
    let mut n = 1;
    if around {
        if on_blank {
            // Blanks, then the word after them.
            if end < le {
                end = run(end).end;
            }
        } else if end < le && wcls(t, end, big, extra) == Class::Blank {
            end = run(end).end;
        } else {
            // No blanks after: take those before.
            if start > ls && wcls(t, t.prev(start), big, extra) == Class::Blank {
                start = run(t.prev(start)).start;
            }
        }
    }
    while n < count && end < le {
        let next = run(end);
        end = next.end;
        if around && end < le && wcls(t, t.prev(end), big, extra) != Class::Blank {
            let blanks = run(end);
            if wcls(t, blanks.start, big, extra) == Class::Blank {
                end = blanks.end;
            }
        }
        n += 1;
    }
    Some(Obj {
        range: start..end,
        linewise: false,
    })
}

/// `ip` `ap`: lines.
fn paragraph(t: &Text, p: usize, around: bool, count: usize) -> Option<Obj> {
    let last = t.last_line();
    let l = t.line_of(p);
    let blank = |l: usize| t.line_empty(l);
    let kind = blank(l);
    let mut s = l;
    while s > 0 && blank(s - 1) == kind {
        s -= 1;
    }
    let mut e = l;
    let mut n = 0;
    let mut cur = kind;
    loop {
        while e < last && blank(e + 1) == cur {
            e += 1;
        }
        n += 1;
        if around && !cur {
            // The blank lines after (or, at the end, before) belong to it.
            if e < last {
                e += 1;
                while e < last && blank(e + 1) {
                    e += 1;
                }
            } else {
                while s > 0 && blank(s - 1) {
                    s -= 1;
                }
            }
            n += 1;
        }
        if n >= count || e >= last {
            break;
        }
        e += 1;
        cur = blank(e);
    }
    Some(Obj {
        range: t.line_start(s)..t.line_end_incl(e),
        linewise: true,
    })
}

/// The open bracket enclosing `p` (the one at `p` itself counts), skipping nested pairs.
fn open_before(t: &Text, p: usize, o: char, c: char) -> Option<usize> {
    if t.char_at(p) == Some(o) {
        return Some(p);
    }
    let mut depth = 0usize;
    let mut b = p;
    if t.char_at(b) == Some(c) {
        // On the closer: its own opener.
        depth = 0;
        if b == 0 {
            return None;
        }
        b = t.prev(b);
        loop {
            let ch = t.char_at(b)?;
            if ch == c {
                depth += 1;
            } else if ch == o {
                if depth == 0 {
                    return Some(b);
                }
                depth -= 1;
            }
            if b == 0 {
                return None;
            }
            b = t.prev(b);
        }
    }
    loop {
        if b == 0 {
            return None;
        }
        b = t.prev(b);
        let ch = t.char_at(b)?;
        if ch == c {
            depth += 1;
        } else if ch == o {
            if depth == 0 {
                return Some(b);
            }
            depth -= 1;
        }
    }
}

/// The closer of the opener at `b`.
fn close_after(t: &Text, b: usize, o: char, c: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = t.next(b);
    while i < t.len() {
        let ch = t.char_at(i)?;
        if ch == o {
            depth += 1;
        } else if ch == c {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        }
        i = t.next(i);
    }
    None
}

/// The inside of a pair from `open` (exclusive) to `close` (exclusive): when the opener
/// ends its line and the closer starts its line, the inside is the lines between.
fn inner_lines(t: &Text, open_end: usize, close: usize) -> Obj {
    let mut s = open_end;
    let mut linewise = false;
    if t.at_line_break(s) {
        let cl = t.line_of(close);
        let before_close = t.slice(t.line_start(cl)..close);
        if before_close.trim().is_empty() && t.line_of(s) < cl {
            s = t.line_end_incl(t.line_of(s));
            let e = t.line_start(cl);
            if s >= e {
                return Obj {
                    range: s..s,
                    linewise: false,
                };
            }
            linewise = true;
            return Obj {
                range: s..e,
                linewise,
            };
        }
    }
    let _ = &mut s;
    Obj {
        range: s..close,
        linewise,
    }
}

/// `i(` `a(` and the other brackets.
fn pair(t: &Text, p: usize, o: char, c: char, around: bool, count: usize) -> Option<Obj> {
    let mut at = p;
    let mut open = None;
    for i in 0..count {
        let from = if i == 0 { at } else { t.prev(at) };
        if i > 0 && at == 0 {
            return None;
        }
        let b = open_before(t, from, o, c)?;
        open = Some(b);
        at = b;
    }
    let open = open?;
    let close = close_after(t, open, o, c)?;
    if around {
        return Some(Obj {
            range: open..t.next(close),
            linewise: false,
        });
    }
    Some(inner_lines(t, t.next(open), close))
}

/// `i"` `a"`: quotes on the cursor's line, paired from the line's start; with the cursor
/// before the first quote, the first pair after it.
fn quote(t: &Text, p: usize, q: char, around: bool) -> Option<Obj> {
    let l = t.line_of(p);
    let (ls, le) = (t.line_start(l), t.line_end(l));
    let mut quotes = Vec::new();
    let mut b = ls;
    let mut escaped = false;
    while b < le {
        let ch = t.char_at(b)?;
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == q {
            quotes.push(b);
        }
        b = t.next(b);
    }
    let pairs: Vec<(usize, usize)> = quotes
        .chunks(2)
        .filter(|c| c.len() == 2)
        .map(|c| (c[0], c[1]))
        .collect();
    let (s, e) = pairs
        .iter()
        .copied()
        .find(|&(s, e)| s <= p && p <= e)
        .or_else(|| pairs.iter().copied().find(|&(s, _)| s > p))?;
    if !around {
        return Some(Obj {
            range: t.next(s)..e,
            linewise: false,
        });
    }
    // Trailing blanks, or leading ones when there are none.
    let mut end = t.next(e);
    let mut start = s;
    let mut trailing = false;
    while end < le && matches!(t.char_at(end), Some(' ' | '\t')) {
        end = t.next(end);
        trailing = true;
    }
    if !trailing {
        while start > ls && matches!(t.char_at(t.prev(start)), Some(' ' | '\t')) {
            start = t.prev(start);
        }
    }
    Some(Obj {
        range: start..end,
        linewise: false,
    })
}

/// A tag at `b`: (`name`, whether it closes, the end of the tag), skipping self-closing
/// tags and comments.
fn tag_at(t: &Text, b: usize) -> Option<(String, bool, usize, bool)> {
    if t.char_at(b) != Some('<') {
        return None;
    }
    let mut i = t.next(b);
    let closing = t.char_at(i) == Some('/');
    if closing {
        i = t.next(i);
    }
    let mut name = String::new();
    while let Some(ch) = t.char_at(i) {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':') {
            name.push(ch);
            i = t.next(i);
        } else {
            break;
        }
    }
    if name.is_empty() {
        return None;
    }
    let mut quote: Option<char> = None;
    let mut prev = '\0';
    while let Some(ch) = t.char_at(i) {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some((name, closing, t.next(i), prev == '/')),
            None => {}
        }
        prev = ch;
        i = t.next(i);
    }
    None
}

/// `it` `at`: HTML and HEEx tags.
fn tag(t: &Text, p: usize, around: bool, count: usize) -> Option<Obj> {
    // Every tag in the text, in order (tags are rare enough that a scan is cheap).
    let mut tags: Vec<(usize, usize, String, bool)> = Vec::new();
    let mut b = 0;
    let len = t.len();
    while b < len {
        if t.char_at(b) == Some('<')
            && let Some((name, closing, end, self_closing)) = tag_at(t, b)
        {
            if !self_closing {
                tags.push((b, end, name, closing));
            }
            b = end;
            continue;
        }
        b = t.next(b);
    }
    // Pair them with a stack.
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (i, tg) in tags.iter().enumerate() {
        if !tg.3 {
            stack.push(i);
        } else if let Some(pos) = stack.iter().rposition(|&o| tags[o].2 == tg.2) {
            let o = stack[pos];
            stack.truncate(pos);
            pairs.push((o, i));
        }
    }
    let mut around_p: Vec<(usize, usize)> = pairs
        .into_iter()
        .filter(|&(o, c)| tags[o].0 <= p && p < tags[c].1)
        .collect();
    around_p.sort_by_key(|&(o, c)| tags[c].1 - tags[o].0);
    let &(o, c) = around_p.get(count - 1)?;
    let (os, oe) = (tags[o].0, tags[o].1);
    let (cs, ce) = (tags[c].0, tags[c].1);
    Some(if around {
        Obj {
            range: os..ce,
            linewise: false,
        }
    } else {
        Obj {
            range: oe..cs,
            linewise: false,
        }
    })
}

/// `ae` / `ie` for one block.
fn block_obj(t: &Text, b: &Block, around: bool) -> Obj {
    if around {
        let (s, e) = (b.outer.start, b.outer.end);
        let (ls, le) = (t.line_of(s), t.line_of(e));
        let whole = t.first_non_blank(ls) == s && t.slice(e..t.line_end(le)).trim().is_empty();
        if whole {
            return Obj {
                range: t.line_start(ls)..t.line_end_incl(le),
                linewise: true,
            };
        }
        return Obj {
            range: s..e,
            linewise: false,
        };
    }
    let (s, e) = (b.inner.start, b.inner.end);
    let rest = t.slice(s..t.line_end(t.line_of(s)));
    if rest.trim().is_empty() && t.line_of(s) < t.line_of(e) {
        let first = t.line_of(s) + 1;
        let el = t.line_of(e);
        let before_end = t.slice(t.line_start(el)..e);
        if before_end.trim().is_empty() {
            if first >= el {
                let at = t.line_start(el);
                return Obj {
                    range: at..at,
                    linewise: false,
                };
            }
            return Obj {
                range: t.line_start(first)..t.line_start(el),
                linewise: true,
            };
        }
    }
    // One line (`do: x` is not a block; `fn x -> x end`): trim the blanks.
    let inner = t.slice(s..e);
    let lead = inner.len() - inner.trim_start().len();
    let trail = inner.len() - inner.trim_end().len();
    Obj {
        range: s + lead..(e - trail).max(s + lead),
        linewise: false,
    }
}

/// Whether the word at `b..e` is the keyword `kw` (not part of a longer name, not `do:`).
fn keyword_at(t: &Text, b: usize, kw: &str) -> bool {
    let e = b + kw.len();
    // `d` before `🇩`: the keyword's end would be inside the next character (found by the
    // random keys, hardening AL).
    if e > t.len() || !t.is_char_boundary(e) || t.slice(b..e) != kw {
        return false;
    }
    let before = if b == 0 { None } else { t.char_at(t.prev(b)) };
    let after = t.char_at(e);
    let word = |c: Option<char>| {
        c.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '?' | '!' | ':' | '.'))
    };
    !word(before) && !word(after) && after != Some(':')
}

/// `do`/`fn`…`end` blocks by keywords, innermost first (no syntax tree). Comments and
/// one-line strings are skipped.
pub fn blocks_by_keywords(t: &Text, p: usize) -> Vec<Block> {
    // Tokens: (start, is_open, len).
    let mut toks: Vec<(usize, bool, usize)> = Vec::new();
    let len = t.len();
    let mut b = 0;
    let mut in_str: Option<char> = None;
    while b < len {
        let ch = t.char_at(b).unwrap_or('\n');
        if let Some(q) = in_str {
            if ch == '\\' {
                b = t.next(t.next(b));
                continue;
            }
            if ch == q || ch == '\n' {
                in_str = None;
            }
            b = t.next(b);
            continue;
        }
        match ch {
            '#' => {
                b = t.line_end_incl(t.line_of(b));
                continue;
            }
            '"' | '\'' => in_str = Some(ch),
            'd' if keyword_at(t, b, "do") => toks.push((b, true, 2)),
            'f' if keyword_at(t, b, "fn") => toks.push((b, true, 2)),
            'e' if keyword_at(t, b, "end") => toks.push((b, false, 3)),
            _ => {}
        }
        b = t.next(b);
    }
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut blocks = Vec::new();
    for (s, open, n) in toks {
        if open {
            stack.push((s, n));
        } else if let Some((os, on)) = stack.pop() {
            let end = s + n;
            let l = t.line_of(os);
            let fn_kw = t.slice(os..os + 2) == "fn";
            let outer_start = if fn_kw { os } else { t.first_non_blank(l) };
            if outer_start <= p && p < end {
                blocks.push(Block {
                    outer: outer_start..end,
                    inner: os + on..s,
                });
            }
        }
    }
    blocks.sort_by_key(|b| b.outer.end - b.outer.start);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_doc::Rope;

    #[test]
    fn keyword_blocks() {
        let src = "defmodule A do\n  def f(x) do\n    x\n  end\nend\n";
        let r = Rope::from_str(src);
        let t = Text::new(&r);
        let p = src.find("x\n").unwrap();
        let b = blocks_by_keywords(&t, p);
        assert_eq!(b.len(), 2);
        assert_eq!(&src[b[0].outer.clone()], "def f(x) do\n    x\n  end");
        let o = block_obj(&t, &b[0], true);
        assert!(o.linewise);
        assert_eq!(&src[o.range], "  def f(x) do\n    x\n  end\n");
        let i = block_obj(&t, &b[0], false);
        assert_eq!(&src[i.range], "    x\n");
    }
}
