//! ExUnit declarations next to `describe`/`test` blocks (ticket D-01, ADR 0251): `@tag`,
//! `@describetag`, `@moduletag`, `doctest` and `use` calls, read from the token array the
//! last [`Scanner::scan_into`] left behind. Read-only: the scan itself is unchanged, and this
//! pass costs one walk over the tokens (no second tokenization).
//!
//! The pass reports *where* each declaration is and the span of its argument text; deciding
//! which tests it applies to (ExUnit's accumulation rules) is the caller's job, using the
//! spans of [`FileSymbols`](crate::FileSymbols)' modules, functions and tests.

use super::Scanner;
use super::lex::{Kw, Op, T};
use crate::span::{Pos, Span};

/// Which ExUnit-related declaration an [`ExUnitDecl`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExUnitDeclKind {
    /// `@tag …`: applies to the next test.
    Tag,
    /// `@describetag …`: applies to the following tests of the enclosing `describe`.
    DescribeTag,
    /// `@moduletag …`: applies to the following tests of the module.
    ModuleTag,
    /// `doctest Module …`: tests generated from documentation at compile time.
    Doctest,
    /// `use Alias, …` (for example `use ExUnit.Case, async: true` or a case template).
    Use,
}

/// One declaration.
///
/// Invariants: `span` covers the whole expression (from `@` or the keyword to the end of the
/// last argument token); `args` covers the argument text and lies inside `span` (empty, at
/// `span.end`, when there are no arguments). Spans refer to the bytes last scanned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExUnitDecl {
    /// What it is.
    pub kind: ExUnitDeclKind,
    /// The whole expression.
    pub span: Span,
    /// The arguments as written (`:slow`, `timeout: 100`, `MyApp.Parser`, `ExUnit.Case,
    /// async: true`).
    pub args: Span,
}

impl Scanner {
    /// Appends the ExUnit declarations of the bytes last passed to [`Scanner::scan`] or
    /// [`Scanner::scan_into`] to `out` (not cleared), in source order.
    ///
    /// `src` must be those same bytes. Declarations inside strings, comments and sigils are
    /// never reported (they are not tokens). Declarations are reported wherever they occur,
    /// including inside function bodies; callers drop those using the symbols' spans.
    /// Allocates nothing beyond `out`'s growth.
    pub fn exunit_decls_into(&self, src: &[u8], out: &mut Vec<ExUnitDecl>) {
        let toks = &self.toks;
        let n = toks.len();
        if n == 0 || toks[n - 1].end as usize > src.len() {
            return;
        }
        let lines = &self.lines;
        let pos = |byte: u32| {
            let line = lines.partition_point(|&s| s <= byte).saturating_sub(1);
            Pos {
                line: line as u32,
                col: byte - lines.get(line).copied().unwrap_or(0),
            }
        };
        let span = |a: u32, b: u32| Span {
            start_byte: a,
            end_byte: b,
            start: pos(a),
            end: pos(b),
        };
        let text = |k: usize| &src[toks[k].start as usize..toks[k].end as usize];
        let mut i = 0;
        while i < n {
            let t = toks[i];
            let kind = match t.kind {
                T::Op if t.is_op(Op::At) && i + 1 < n && toks[i + 1].start == t.end => {
                    match (toks[i + 1].kind, text(i + 1)) {
                        (T::Ident, b"tag") => Some(ExUnitDeclKind::Tag),
                        (T::Ident, b"describetag") => Some(ExUnitDeclKind::DescribeTag),
                        (T::Ident, b"moduletag") => Some(ExUnitDeclKind::ModuleTag),
                        _ => None,
                    }
                }
                T::Ident if statement_start(self, i) => match t.kw() {
                    Kw::Use => Some(ExUnitDeclKind::Use),
                    Kw::None if text(i) == b"doctest" => Some(ExUnitDeclKind::Doctest),
                    _ => None,
                },
                _ => None,
            };
            let Some(kind) = kind else {
                i += 1;
                continue;
            };
            let first = if matches!(t.kind, T::Op) {
                i + 2
            } else {
                i + 1
            };
            let last = expr_end(self, first);
            let (args, end) = match last {
                Some(l) => (span(toks[first].start, toks[l].end), toks[l].end),
                None => {
                    let e = toks[first - 1].end;
                    (span(e, e), e)
                }
            };
            // `use` and `doctest` need an argument; a bare identifier is a variable or call.
            if last.is_some() || matches!(kind, ExUnitDeclKind::Tag) {
                out.push(ExUnitDecl {
                    kind,
                    span: span(t.start, end),
                    args,
                });
            }
            i = last.map_or(first, |l| l + 1);
        }
    }
}

/// Whether token `i` starts a statement: first token, or after a newline or `;`, or right
/// after `do`.
fn statement_start(s: &Scanner, i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let t = s.toks[i];
    let prev = s.toks[i - 1];
    t.nl() || matches!(prev.kind, T::Semi | T::Do)
}

/// Last token of the argument expression starting at `first` (an Elixir call without
/// parentheses extends to the end of its line, continued after a trailing `,` or binary
/// operator, or before a leading binary operator); `None` if there is no argument.
fn expr_end(s: &Scanner, first: usize) -> Option<usize> {
    let toks = &s.toks;
    let n = toks.len();
    if first >= n {
        return None;
    }
    let ends = |k: usize| {
        matches!(
            toks[k].kind,
            T::Semi | T::Close | T::End | T::BlockKw | T::Do | T::StrClose | T::IClose
        )
    };
    if toks[first].nl() || ends(first) {
        return None;
    }
    let mut k = first;
    loop {
        let t = toks[k];
        let last = if t.is_opener() && t.link != super::lex::NO_LINK {
            (t.link as usize).min(n - 1)
        } else {
            k
        };
        let next = last + 1;
        if next >= n || ends(next) {
            return Some(last);
        }
        let nt = toks[next];
        if nt.nl() {
            let continues = matches!(toks[last].kind, T::Comma)
                || toks[last].op().is_some_and(|o| !matches!(o, Op::At))
                || nt.op().is_some_and(|o| {
                    !matches!(
                        o,
                        Op::At | Op::Amp | Op::Bang | Op::Caret | Op::Not | Op::Percent
                    )
                });
            if !continues {
                return Some(last);
            }
        }
        k = next;
    }
}
