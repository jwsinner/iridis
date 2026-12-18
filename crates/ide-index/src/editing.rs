//! Syntax-aware editing facts for an open document (B-02, spec C0): fold ranges, matching
//! delimiters, the enclosing module/function/clause for breadcrumbs, and line-comment
//! toggling.
//!
//! Everything here reads the current tree of a [`ParsedFile`] (kept current by every edit,
//! deferred or not) or plain text; nothing allocates per call except the caller's output
//! vectors, which are reused.

use std::ops::Range;

use tree_sitter::Node;

use crate::extract::{FileSymbols, NONE, TestKind};
use crate::parsed::ParsedFile;

/// A foldable region: lines `start_line + 1 ..= end_line - 1` can be hidden; `start_line`
/// holds the opener (`do`, `fn`, `[`, `"""`) and `end_line` the closer (`end`, `]`, `"""`),
/// both staying visible.
///
/// Invariant: `end_line >= start_line + 2` (a region with nothing between opener and closer
/// is not reported).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fold {
    /// 0-based line of the opener.
    pub start_line: u32,
    /// 0-based line of the closer.
    pub end_line: u32,
}

/// Which syntactic region a byte offset sits in, for editing decisions (auto-pairing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextContext {
    /// Code (including `#{...}` interpolations inside strings).
    Code,
    /// Inside a string, charlist, sigil or heredoc.
    String,
    /// Inside a comment.
    Comment,
}

/// The innermost definitions enclosing a byte offset (indices into [`FileSymbols`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Enclosing {
    /// Innermost module ([`FileSymbols::modules`]).
    pub module: Option<u32>,
    /// Innermost function ([`FileSymbols::functions`]).
    pub function: Option<u32>,
    /// The clause of `function` containing the offset: its 0-based position among the
    /// function's clauses.
    pub clause: Option<u32>,
    /// Innermost ExUnit `describe` ([`FileSymbols::tests`]).
    pub describe: Option<u32>,
    /// Innermost ExUnit `test` ([`FileSymbols::tests`]).
    pub test: Option<u32>,
}

impl FileSymbols {
    /// The module, function, clause and test block enclosing `byte` (breadcrumbs). Linear in
    /// the number of definitions, no allocation.
    pub fn enclosing(&self, byte: u32) -> Enclosing {
        let module = self.module_at(byte).map(|m| m as u32);
        let function = self.function_at(byte);
        let clause = function.and_then(|f| {
            self.clauses_of(&self.functions[f])
                .iter()
                .position(|c| c.span.start_byte <= byte && byte < c.span.end_byte)
                .map(|i| i as u32)
        });
        let mut describe = None;
        let mut test = None;
        for (i, t) in self.tests.iter().enumerate() {
            if t.span.start_byte <= byte && byte < t.span.end_byte {
                match t.kind {
                    TestKind::Describe => describe = Some(i as u32),
                    TestKind::Test => test = Some(i as u32),
                }
            }
        }
        Enclosing {
            module,
            function: function.map(|f| f as u32),
            clause,
            describe,
            test,
        }
    }

    /// Module indices from the outermost to `module` (for a full dotted name).
    pub fn module_chain(&self, module: u32, out: &mut Vec<u32>) {
        out.clear();
        let mut m = module;
        while m != NONE && (m as usize) < self.modules.len() {
            out.push(m);
            m = self.modules[m as usize].parent;
        }
        out.reverse();
    }
}

impl ParsedFile {
    /// Fold regions whose lines intersect `lines` (inclusive), sorted by start line, into
    /// `out` (cleared first): `do ... end` blocks, `fn ... end`, heredocs and multi-line
    /// sigils, and multi-line lists, tuples, maps and bitstrings.
    pub fn folds_into(&self, lines: std::ops::RangeInclusive<u32>, out: &mut Vec<Fold>) {
        folds_of(self.tree(), lines, out);
    }

    /// The delimiter pair at the cursor: when `byte` is at or just after an opening or
    /// closing delimiter (`(`/`)`, `[`/`]`, `{`/`}`, `<<`/`>>`, `do`/`end`, `fn`/`end`),
    /// the byte ranges of the opener and its closer. `None` elsewhere or when the pair is
    /// incomplete (a syntax error).
    pub fn matching_pair(&self, byte: usize) -> Option<(Range<usize>, Range<usize>)> {
        let root = self.tree().root_node();
        // Prefer the token right at the cursor, then the one just before it.
        let mut candidates = [None, None];
        candidates[0] = root.descendant_for_byte_range(byte, byte + 1);
        if byte > 0 {
            candidates[1] = root.descendant_for_byte_range(byte - 1, byte);
        }
        for node in candidates.into_iter().flatten() {
            if node.child_count() != 0 || node.is_missing() {
                continue;
            }
            let at = if node.start_byte() <= byte && byte <= node.end_byte() {
                node
            } else {
                continue;
            };
            if let Some(pair) = pair_of(at) {
                return Some(pair);
            }
        }
        None
    }

    /// Whether `byte` is in code, a string or a comment (for auto-pairing decisions).
    pub fn context_at(&self, byte: usize) -> TextContext {
        let root = self.tree().root_node();
        let byte = byte.min(self.text().len());
        let mut node = root.descendant_for_byte_range(byte, byte);
        if node.is_none() && byte > 0 {
            node = root.descendant_for_byte_range(byte - 1, byte - 1);
        }
        let mut current = node;
        while let Some(n) = current {
            match n.kind() {
                "interpolation" => return TextContext::Code,
                "comment" => {
                    // At the very start of the comment the cursor is still in code.
                    return if byte > n.start_byte() {
                        TextContext::Comment
                    } else {
                        TextContext::Code
                    };
                }
                "string" | "charlist" | "sigil" | "quoted_atom" | "quoted_keyword" => {
                    // Before the opening delimiter or after the closing one: code.
                    return if byte > n.start_byte() && byte < n.end_byte() {
                        TextContext::String
                    } else {
                        TextContext::Code
                    };
                }
                _ => {}
            }
            current = n.parent();
        }
        TextContext::Code
    }
}

/// [`ParsedFile::folds_into`] for any tree (a detached reparse's, on its worker).
pub(crate) fn folds_of(
    tree: &tree_sitter::Tree,
    lines: std::ops::RangeInclusive<u32>,
    out: &mut Vec<Fold>,
) {
    out.clear();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        collect_folds(child, &lines, out);
    }
    out.sort_unstable_by_key(|f| (f.start_line, std::cmp::Reverse(f.end_line)));
    out.dedup_by_key(|f| f.start_line);
}

fn collect_folds(node: Node<'_>, lines: &std::ops::RangeInclusive<u32>, out: &mut Vec<Fold>) {
    let start = node.start_position().row as u32;
    let end = node.end_position().row as u32;
    // A node on one line has no child spanning two lines.
    if end == start || end < *lines.start() || start > *lines.end() {
        return;
    }
    let foldable = matches!(
        node.kind(),
        "do_block"
            | "anonymous_function"
            | "string"
            | "charlist"
            | "sigil"
            | "list"
            | "tuple"
            | "map"
            | "bitstring"
    );
    if foldable && end >= start + 2 {
        out.push(Fold {
            start_line: start,
            end_line: end,
        });
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_folds(child, lines, out);
    }
}

/// The closing token kind for an opening one.
fn closer_of(open: &str) -> Option<&'static str> {
    Some(match open {
        "(" => ")",
        "[" => "]",
        "{" => "}",
        "<<" => ">>",
        "do" | "fn" => "end",
        _ => return None,
    })
}

fn is_closer(kind: &str) -> bool {
    matches!(kind, ")" | "]" | "}" | ">>" | "end")
}

fn range(n: Node<'_>) -> Range<usize> {
    n.start_byte()..n.end_byte()
}

/// The pair `tok` belongs to, searching its siblings (delimiters of one construct are
/// children of the same node).
fn pair_of(tok: Node<'_>) -> Option<(Range<usize>, Range<usize>)> {
    if tok.is_named() {
        return None;
    }
    let kind = tok.kind();
    if let Some(close) = closer_of(kind) {
        let mut sib = tok.next_sibling();
        while let Some(s) = sib {
            if !s.is_named() && s.kind() == close && !s.is_missing() {
                return Some((range(tok), range(s)));
            }
            sib = s.next_sibling();
        }
        return None;
    }
    if is_closer(kind) {
        let mut sib = tok.prev_sibling();
        while let Some(s) = sib {
            if !s.is_named() && closer_of(s.kind()) == Some(kind) {
                return Some((range(s), range(tok)));
            }
            sib = s.prev_sibling();
        }
    }
    None
}

/// Toggles `#` line comments on `lines` (whole lines, `\n`-separated, as selected) and
/// writes the result to `out` (cleared first).
///
/// If every non-blank line is a comment, one `#` (and one following space) is removed from
/// each; otherwise `# ` is inserted on every non-blank line at the smallest indentation of
/// the non-blank lines (so a commented block keeps its shape). Blank lines are unchanged.
/// Line terminators (`\n`, `\r\n`) are preserved exactly.
pub fn toggle_line_comments(lines: &str, out: &mut String) {
    out.clear();
    out.reserve(lines.len() + 16);
    let mut min_indent = usize::MAX;
    let mut all_commented = true;
    let mut any = false;
    for line in lines.split('\n') {
        let body = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = body.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            continue;
        }
        any = true;
        min_indent = min_indent.min(body.len() - trimmed.len());
        if !trimmed.starts_with('#') {
            all_commented = false;
        }
    }
    if !any {
        out.push_str(lines);
        return;
    }
    let mut first = true;
    for line in lines.split('\n') {
        if !first {
            out.push('\n');
        }
        first = false;
        let (body, cr) = match line.strip_suffix('\r') {
            Some(b) => (b, "\r"),
            None => (line, ""),
        };
        let trimmed = body.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            out.push_str(body);
        } else if all_commented {
            let indent = body.len() - trimmed.len();
            out.push_str(&body[..indent]);
            let rest = &trimmed[1..];
            out.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        } else {
            out.push_str(&body[..min_indent]);
            out.push_str("# ");
            out.push_str(&body[min_indent..]);
        }
        out.push_str(cr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "defmodule A do\n  @moduledoc \"\"\"\n  Docs.\n  \"\"\"\n\n  def f(x) do\n    case x do\n      1 -> [\n        :a,\n        :b\n      ]\n      _ -> fn y ->\n        y\n      end\n    end\n  end\n\n  def g(1), do: :one\n  def g(n) when n > 1 do\n    n\n  end\nend\n";

    #[test]
    fn folds_cover_blocks_heredocs_and_lists() {
        let p = ParsedFile::new(SRC);
        let mut folds = Vec::new();
        p.folds_into(0..=u32::MAX, &mut folds);
        let got: Vec<(u32, u32)> = folds.iter().map(|f| (f.start_line, f.end_line)).collect();
        assert_eq!(
            got,
            [
                (0, 21),
                (1, 3),
                (5, 15),
                (6, 14),
                (7, 10),
                (11, 13),
                (18, 20)
            ]
        );
        // Restricted to lines 8..=8: the enclosing folds only.
        p.folds_into(8..=8, &mut folds);
        let got: Vec<(u32, u32)> = folds.iter().map(|f| (f.start_line, f.end_line)).collect();
        assert_eq!(got, [(0, 21), (5, 15), (6, 14), (7, 10)]);
    }

    #[test]
    fn matching_pairs() {
        let p = ParsedFile::new(SRC);
        let at = |needle: &str, nth: usize| {
            SRC.match_indices(needle)
                .nth(nth)
                .map(|(i, _)| i)
                .expect("needle")
        };
        // `do` of the module and its `end` (the last one).
        let do0 = at("do", 0);
        let end_last = SRC.rfind("end").unwrap();
        assert_eq!(
            p.matching_pair(do0),
            Some((do0..do0 + 2, end_last..end_last + 3))
        );
        // Cursor right after `end` of the module.
        assert_eq!(
            p.matching_pair(end_last + 3),
            Some((do0..do0 + 2, end_last..end_last + 3))
        );
        // `(` of `f(x)`.
        let open = at("f(x)", 0) + 1;
        assert_eq!(
            p.matching_pair(open),
            Some((open..open + 1, open + 2..open + 3))
        );
        // `[` .. `]` across lines.
        let lb = at("[", 0);
        let rb = at("]", 0);
        assert_eq!(p.matching_pair(rb + 1), Some((lb..lb + 1, rb..rb + 1)));
        // `fn` .. `end`.
        let f = at("fn y", 0);
        let (o, c) = p.matching_pair(f).unwrap();
        assert_eq!(o, f..f + 2);
        assert_eq!(&SRC[c], "end");
        // Inside an identifier: nothing.
        assert_eq!(p.matching_pair(at("moduledoc", 0) + 3), None);
    }

    #[test]
    fn context_classifies_strings_comments_and_interpolation() {
        let src = "x = \"a #{b} c\" # note\ny = ~s(z)\n";
        let p = ParsedFile::new(src);
        assert_eq!(p.context_at(0), TextContext::Code);
        assert_eq!(p.context_at(src.find("a #").unwrap()), TextContext::String);
        assert_eq!(p.context_at(src.find("b}").unwrap()), TextContext::Code);
        assert_eq!(
            p.context_at(src.find("note").unwrap()),
            TextContext::Comment
        );
        assert_eq!(p.context_at(src.find('z').unwrap()), TextContext::String);
        // Before the opening quote: still code.
        assert_eq!(p.context_at(src.find('"').unwrap()), TextContext::Code);
    }

    #[test]
    fn enclosing_names_module_function_and_clause() {
        let p = ParsedFile::new(SRC);
        let s = p.symbols();
        let e = s.enclosing(SRC.find("n\n  end").unwrap() as u32);
        assert_eq!(e.module, Some(0));
        let f = &s.functions[e.function.unwrap() as usize];
        assert_eq!(p.slice(f.name), "g");
        assert_eq!(e.clause, Some(1));
        let e = s.enclosing(SRC.find(":one").unwrap() as u32);
        assert_eq!(e.clause, Some(0));
        let e = s.enclosing(SRC.find("Docs").unwrap() as u32);
        assert_eq!((e.module, e.function), (Some(0), None));
        let mut chain = Vec::new();
        s.module_chain(0, &mut chain);
        assert_eq!(chain, [0]);
    }

    #[test]
    fn enclosing_finds_tests() {
        let src = "defmodule T do\n  use ExUnit.Case\n  describe \"d\" do\n    test \"t\" do\n      assert 1\n    end\n  end\nend\n";
        let p = ParsedFile::new(src);
        let e = p.symbols().enclosing(src.find("assert").unwrap() as u32);
        assert!(e.describe.is_some() && e.test.is_some());
    }

    #[test]
    fn comment_toggle_adds_at_min_indent_and_removes() {
        let mut out = String::new();
        toggle_line_comments("  a\n    b\n\n  c", &mut out);
        assert_eq!(out, "  # a\n  #   b\n\n  # c");
        let mut back = String::new();
        toggle_line_comments(&out, &mut back);
        assert_eq!(back, "  a\n    b\n\n  c");
        // Mixed: some commented → comment all.
        toggle_line_comments("# a\nb", &mut out);
        assert_eq!(out, "# # a\n# b");
        // CRLF preserved; `#` without a space removed.
        toggle_line_comments("#a\r\n  #b\r\n", &mut out);
        assert_eq!(out, "a\r\n  b\r\n");
        toggle_line_comments("   \n", &mut out);
        assert_eq!(out, "   \n");
    }
}
