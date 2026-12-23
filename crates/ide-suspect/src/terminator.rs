//! A missing `end`, an extra `end` and an unclosed bracket (ADR 0854).
//!
//! The compiler reports where it gave up: the `do` it could not close (often the
//! `defmodule`'s, because a later `end` closed the wrong block) and the end of the file.
//! The block that really lost its `end` is found from the block pairs ([`crate::scan`])
//! and the indentation, the way a reader finds it:
//!
//! 1. The first block whose `end` sits *left of* its opener's line (an `end` at the
//!    `defmodule`'s indentation closing a `def`) is the one that lost its own `end`.
//! 2. Its `end` belongs before the first code line after the opener whose indentation
//!    goes back to the opener's level or less, after the last code line above it.
//! 3. With no such block, the innermost opener still open at the end of the file lost
//!    its `end`, placed the same way (at the end of the file if nothing goes back).
//!
//! Both are labelled **likely** (the reason says which rule), and the fix inserts `end`
//! at the opener's indentation.

use crate::scan::{OpenKind, Scan, scan};
use crate::{Edit, Label, edit};

/// Where a missing `end` likely goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingEnd {
    /// 1-based line of the opener (`def … do`) that lost its `end`.
    pub opener: u32,
    /// The new `end` goes after this 1-based line.
    pub after: u32,
    /// The edit inserting it.
    pub edit: Edit,
    /// Why.
    pub label: Label,
}

/// Finds where the missing `end` of `text` (of `file`) likely goes.
pub fn missing_end(file: &str, text: &str) -> Option<MissingEnd> {
    let s = scan(text);
    // 1. A block closed by an `end` left of its opener.
    let wrong = s
        .blocks
        .iter()
        .filter(|b| b.open.kind == OpenKind::Do && b.end_first && b.end_line != b.open.line)
        .filter(|b| s.indent(b.end_line) < level_of(&s, text, b.open.line))
        .min_by_key(|b| b.end_at);
    let (opener, why) = match wrong {
        Some(b) => (
            b.open.line,
            format!(
                "the `end` on line {} is left of line {}'s `do`, so it closes an outer block",
                b.end_line + 1,
                b.open.line + 1
            ),
        ),
        None => {
            let o = s.unclosed.iter().rev().find(|o| o.kind == OpenKind::Do)?;
            (
                o.line,
                format!(
                    "line {}'s `do` is still open at the end of the file",
                    o.line + 1
                ),
            )
        }
    };
    let (after, insert_at) = place_after(&s, text, opener);
    let indent = " ".repeat(level_of(&s, text, opener) as usize);
    let at_eof = insert_at >= text.len();
    let new = if at_eof && !text.ends_with('\n') {
        format!("\n{indent}end\n")
    } else {
        format!("{indent}end\n")
    };
    let back = s
        .lines
        .iter()
        .enumerate()
        .skip(opener as usize + 1)
        .find(|(i, l)| {
            !l.no_code && l.indent <= level_of(&s, text, opener) && !continues(&s, text, *i)
        })
        .map(|(i, _)| i as u32 + 1);
    let why = match back {
        Some(l) => format!("{why}; indentation goes back to its level at line {l}"),
        None => why,
    };
    Some(MissingEnd {
        opener: opener + 1,
        after: after + 1,
        edit: edit(file, text, insert_at..insert_at, new),
        label: Label::likely(why),
    })
}

/// The indentation of the statement whose `do` is on 0-based `line`: a `do` on a
/// continuation line (`into: %{} do` after `for x <- xs,`) belongs to the line the
/// expression starts on, which its `end` lines up with.
pub fn level_of(s: &Scan, text: &str, line: u32) -> u32 {
    let mut l = line as usize;
    while l > 0 {
        let prev = (0..l).rev().find(|i| !s.lines[*i].no_code);
        let Some(p) = prev else { break };
        let pt = text[s.lines[p].start..s.lines[p].end].trim_end();
        let ct = text[s.lines[l].start..s.lines[l].end].trim_start();
        let continued = pt.ends_with(',')
            || pt.ends_with('\\')
            || ct.starts_with("|>")
            || ct.starts_with("when ")
            || ct.starts_with("and ")
            || ct.starts_with("or ");
        if !continued {
            break;
        }
        l = p;
    }
    s.lines[l].indent
}

/// Whether 0-based `line` continues a block at its opener's level (`else`, `rescue`,
/// `catch`, `after`) rather than leaving it.
fn continues(s: &Scan, text: &str, line: usize) -> bool {
    let l = &s.lines[line];
    let t = text[l.start..l.end].trim_start();
    ["else", "rescue", "catch", "after"].iter().any(|k| {
        t.strip_prefix(k)
            .is_some_and(|r| r.is_empty() || r.starts_with([' ', '\r']))
    })
}

/// The 0-based line after which the `end` of `opener` goes, and the byte offset to insert
/// at (the start of the following line).
fn place_after(s: &Scan, text: &str, opener: u32) -> (u32, usize) {
    let level = level_of(s, text, opener);
    let back = s
        .lines
        .iter()
        .enumerate()
        .skip(opener as usize + 1)
        .find(|(i, l)| !l.no_code && l.indent <= level && !continues(s, text, *i))
        .map(|(i, _)| i);
    let limit = back.unwrap_or(s.lines.len());
    // The last code line before `limit` (at least the opener).
    let last = (opener as usize..limit)
        .rev()
        .find(|i| !s.lines[*i].no_code)
        .unwrap_or(opener as usize);
    let at = s
        .lines
        .get(last + 1)
        .map_or(text.len(), |l| l.start.min(text.len()));
    (last as u32, at)
}

/// An `end` with no `do` (`unexpected reserved word: end`): the compiler's hint line if it
/// gave one ("the "end" on line 5 may not have a matching "do""), else the first `end`
/// right of its opener's indentation or with no opener. 1-based line and why.
pub fn extra_end(text: &str, message: &str) -> Option<(u32, Label)> {
    if let Some(l) = crate::compiler::between(message, "the \"end\" on line ", " ")
        .and_then(|n| n.parse::<u32>().ok())
    {
        return Some((l, Label::likely("the compiler's hint, from indentation")));
    }
    let s = scan(text);
    s.blocks
        .iter()
        .filter(|b| b.open.kind == OpenKind::Do && b.end_first)
        .find(|b| s.indent(b.end_line) > level_of(&s, text, b.open.line))
        .map(|b| {
            (
                b.end_line + 1,
                Label::likely(format!(
                    "this `end` is right of line {}'s `do`",
                    b.open.line + 1
                )),
            )
        })
        .or_else(|| {
            s.stray_ends
                .first()
                .map(|l| (*l + 1, Label::likely("this `end` has no opener")))
        })
}

/// The edit deleting 1-based `line` of `text` (with its line break).
pub fn delete_line(file: &str, text: &str, line: u32) -> Option<Edit> {
    let r = crate::line_range(text, line)?;
    let end = if text[r.end..].starts_with("\r\n") {
        r.end + 2
    } else if text[r.end..].starts_with('\n') {
        r.end + 1
    } else {
        r.end
    };
    Some(edit(file, text, r.start..end, ""))
}

/// An unclosed `(`, `[` or `{`: if the opener's line has one more opener than closers and
/// the next code line does not continue it (its indentation is not deeper), the closer
/// likely belongs at the end of that line. (1-based line, edit, why).
pub fn missing_bracket(file: &str, text: &str, close: Option<char>) -> Option<(u32, Edit, Label)> {
    let s = scan(text);
    let want = match close {
        Some(')') => Some(b'('),
        Some(']') => Some(b'['),
        Some('}') => Some(b'{'),
        Some(_) => return None,
        None => None,
    };
    let (open, line, _) = *s
        .open_brackets
        .iter()
        .rev()
        .find(|(b, _, _)| want.is_none_or(|w| *b == w))?;
    let close = match open {
        b'(' => ')',
        b'[' => ']',
        _ => '}',
    };
    let l = s.lines.get(line as usize)?;
    let next = s.lines.iter().skip(line as usize + 1).find(|x| !x.no_code);
    if next.is_some_and(|n| n.indent > l.indent) {
        return None;
    }
    let body = &text[l.start..l.end];
    let code_end = l.start + body.trim_end().len();
    Some((
        line + 1,
        edit(file, text, code_end..code_end, close.to_string()),
        Label::likely(format!(
            "the `{}` on line {} is never closed and the next line does not continue it",
            open as char,
            line + 1
        )),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply_edits;

    #[test]
    fn a_def_that_lost_its_end() {
        let src = "defmodule Greeter do\n  def hello(name) do\n    \"Hello, \" <> name\nend\n";
        let m = missing_end("lib/g.ex", src).unwrap();
        assert_eq!((m.opener, m.after), (2, 3));
        assert_eq!(
            apply_edits(src, &[&m.edit]).unwrap(),
            "defmodule Greeter do\n  def hello(name) do\n    \"Hello, \" <> name\n  end\nend\n"
        );
    }

    #[test]
    fn an_if_in_the_middle_of_a_module() {
        let src = "defmodule A do\n  def a(x) do\n    if x do\n      1\n    else\n      2\n\n  end\n\n  def b, do: 2\nend\n";
        let m = missing_end("a.ex", src).unwrap();
        assert_eq!((m.opener, m.after), (3, 6), "{m:?}");
    }

    #[test]
    fn the_module_lost_its_end() {
        let src = "defmodule A do\n  def a, do: 1\n";
        let m = missing_end("a.ex", src).unwrap();
        assert_eq!((m.opener, m.after), (1, 2));
        assert_eq!(
            apply_edits(src, &[&m.edit]).unwrap(),
            "defmodule A do\n  def a, do: 1\nend\n"
        );
    }

    #[test]
    fn an_extra_end() {
        let src = "defmodule A do\n  def a do\n    1\n  end\n  end\nend\n";
        assert_eq!(extra_end(src, "").map(|x| x.0), Some(5));
    }
}
