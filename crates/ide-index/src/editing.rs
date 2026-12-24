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

/// A `do … end` or `fn … end` block (Vim's `ae`/`ie`, V-01).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoBlock {
    /// The whole expression: from the call that owns the `do` (`def foo(x)`) to the end of
    /// `end`; for `fn`, from `fn`.
    pub outer: Range<usize>,
    /// After `do` (or `fn`) up to the start of `end`.
    pub inner: Range<usize>,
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

    /// The complete `do … end` and `fn … end` blocks enclosing `byte`, innermost first, into
    /// `out` (cleared first). Walks the ancestors of one node; allocates only `out`.
    pub fn do_blocks_at(&self, byte: usize, out: &mut Vec<DoBlock>) {
        out.clear();
        let byte = byte.min(self.text().len());
        let mut node = self
            .tree()
            .root_node()
            .descendant_for_byte_range(byte, byte);
        while let Some(n) = node {
            let block = match n.kind() {
                "call" => {
                    let mut cursor = n.walk();
                    let found = n
                        .named_children(&mut cursor)
                        .find(|c| c.kind() == "do_block");
                    found.and_then(|db| {
                        keyword_block(db, "do").map(|inner| (n.start_byte(), inner, db.end_byte()))
                    })
                }
                "anonymous_function" => {
                    keyword_block(n, "fn").map(|inner| (n.start_byte(), inner, n.end_byte()))
                }
                _ => None,
            };
            if let Some((start, inner, end)) = block {
                out.push(DoBlock {
                    outer: start..end,
                    inner,
                });
            }
            node = n.parent();
        }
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

/// The inside of a node opened by keyword `open` and closed by `end`: after the opener up
/// to the start of `end`. `None` when either is missing (a syntax error).
fn keyword_block(n: Node<'_>, open: &str) -> Option<Range<usize>> {
    let count = n.child_count();
    let first = n.child(0)?;
    let last = n.child(count.checked_sub(1)?)?;
    if first.kind() != open || last.kind() != "end" || first.is_missing() || last.is_missing() {
        return None;
    }
    Some(first.end_byte()..last.start_byte())
}

/// Toggles `#` line comments on `lines` (whole lines, `\n`-separated, as selected) and
/// writes the result to `out` (cleared first).
///
/// If every non-blank line is a comment, one `#` (and one following space) is removed from
/// each; otherwise `# ` is inserted on every non-blank line at the smallest indentation of
/// the non-blank lines (so a commented block keeps its shape). Blank lines are unchanged.
/// Line terminators (`\n`, `\r\n`) are preserved exactly.
pub fn toggle_line_comments(lines: &str, out: &mut String) {
    toggle_comments(lines, CommentStyle::Hash, out);
}

/// How a line is commented out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentStyle {
    /// Elixir's `# `.
    Hash,
    /// HEEx's `<%!-- … --%>` around the line (a `#` would show in the rendered page;
    /// ZED-06, ADR 1137).
    Heex,
}

const HEEX_OPEN: &str = "<%!--";
const HEEX_CLOSE: &str = "--%>";

/// The comment style for lines starting at byte `at` of `src`: HEEx inside a `.heex`
/// template (`template`) or inside a `~H` sigil, else `#`.
pub fn comment_style_at(src: &str, at: usize, template: bool) -> CommentStyle {
    if template {
        return CommentStyle::Heex;
    }
    let inside = crate::framework::heex::regions(src.as_bytes(), false)
        .iter()
        .any(|&(s, e)| s <= at && at < e);
    if inside {
        CommentStyle::Heex
    } else {
        CommentStyle::Hash
    }
}

/// [`toggle_line_comments`] in a given style. HEEx: every non-blank line is wrapped as
/// `<%!-- line --%>` after its indentation, or unwrapped when every one already is. HEEx
/// comments don't nest, so a line that already is one stays as it is when the others are
/// wrapped, and a line with a `--%>` inside it can't be wrapped at all: it is left alone.
/// Returns how many lines were left alone for that (always 0 for `#`).
pub fn toggle_comments(lines: &str, style: CommentStyle, out: &mut String) -> usize {
    if style == CommentStyle::Heex {
        return toggle_heex_comments(lines, out);
    }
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
        return 0;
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
    0
}

/// Whether the line is one whole HEEx comment: it opens with `<%!--`, and the first `--%>`
/// after that ends the line. `<%!-- a --%> <p/> <%!-- b --%>` is two comments with markup
/// between, not one (hardening U, ADR 1224).
fn heex_commented(trimmed: &str) -> bool {
    let t = trimmed.trim_end();
    t.len() >= HEEX_OPEN.len() + HEEX_CLOSE.len()
        && t.starts_with(HEEX_OPEN)
        && t[HEEX_OPEN.len()..].find(HEEX_CLOSE)
            == Some(t.len() - HEEX_OPEN.len() - HEEX_CLOSE.len())
}

fn toggle_heex_comments(lines: &str, out: &mut String) -> usize {
    out.clear();
    out.reserve(lines.len() + 32);
    // A line with `--%>` that isn't one whole comment can't be wrapped (the comment would
    // end there) and isn't a comment to unwrap: the toggle leaves it and decides by the rest.
    let stuck = |trimmed: &str| !heex_commented(trimmed) && trimmed.contains(HEEX_CLOSE);
    let mut all_commented = true;
    let mut any = false;
    let mut left = 0;
    for line in lines.split('\n') {
        let body = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = body.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            continue;
        }
        if stuck(trimmed) {
            left += 1;
            continue;
        }
        any = true;
        all_commented &= heex_commented(trimmed);
    }
    if !any {
        out.push_str(lines);
        return left;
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
        let indent = &body[..body.len() - trimmed.len()];
        if trimmed.is_empty() || stuck(trimmed) {
            out.push_str(body);
        } else if all_commented {
            let t = trimmed.trim_end();
            let inner = &t[HEEX_OPEN.len()..t.len() - HEEX_CLOSE.len()];
            let inner = inner.strip_prefix(' ').unwrap_or(inner);
            let inner = inner.strip_suffix(' ').unwrap_or(inner);
            out.push_str(indent);
            out.push_str(inner);
        } else if heex_commented(trimmed) {
            // Already a comment: wrapping it again would nest.
            out.push_str(body);
        } else {
            out.push_str(indent);
            out.push_str(HEEX_OPEN);
            out.push(' ');
            out.push_str(trimmed);
            out.push(' ');
            out.push_str(HEEX_CLOSE);
        }
        out.push_str(cr);
    }
    left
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
    fn do_blocks_innermost_first() {
        let p = ParsedFile::new(SRC);
        let mut out = Vec::new();
        // Inside `y` in `fn y ->\n        y\n      end`.
        let at = SRC.find("        y\n").unwrap() + 8;
        p.do_blocks_at(at, &mut out);
        let outer: Vec<&str> = out.iter().map(|b| &SRC[b.outer.clone()]).collect();
        assert!(outer[0].starts_with("fn y ->") && outer[0].ends_with("end"));
        assert!(outer[1].starts_with("case x do"));
        assert!(outer[2].starts_with("def f(x) do"));
        assert!(outer[3].starts_with("defmodule A do"));
        assert_eq!(out.len(), 4);
        assert_eq!(
            &SRC[out[2].inner.clone()],
            &SRC[SRC.find("def f(x) do").unwrap() + 11
                ..SRC.find("\n  end\n\n  def g").unwrap() + 3]
        );
        // On `def` itself: that def's block (the call starts there), not just the module.
        p.do_blocks_at(SRC.find("def g(n)").unwrap(), &mut out);
        assert!(SRC[out[0].outer.clone()].starts_with("def g(n) when n > 1 do"));
        // `do:` is not a block.
        p.do_blocks_at(SRC.find(":one").unwrap(), &mut out);
        assert!(SRC[out[0].outer.clone()].starts_with("defmodule A do"));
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

    /// ZED-06: markup is commented with `<%!-- --%>`, each line after its indentation,
    /// and a second toggle gives the lines back.
    #[test]
    fn heex_comment_toggle_wraps_and_unwraps() {
        let mut out = String::new();
        toggle_comments("<div>x</div>", CommentStyle::Heex, &mut out);
        assert_eq!(out, "<%!-- <div>x</div> --%>");
        let mut back = String::new();
        toggle_comments(&out, CommentStyle::Heex, &mut back);
        assert_eq!(back, "<div>x</div>");
        let lines = "  <p>\r\n\r\n    <%= @x %>\r\n  </p>";
        toggle_comments(lines, CommentStyle::Heex, &mut out);
        assert_eq!(
            out,
            "  <%!-- <p> --%>\r\n\r\n    <%!-- <%= @x %> --%>\r\n  <%!-- </p> --%>"
        );
        toggle_comments(&out, CommentStyle::Heex, &mut back);
        assert_eq!(back, lines);
        // One line not commented: the others are commented, and a line that already is
        // stays as it is. HEEx comments don't nest: `<%!-- <%!-- a --%> --%>` would end
        // at the first `--%>` and show the second (hardening R, ADR 1198).
        toggle_comments("<%!-- a --%>\nb", CommentStyle::Heex, &mut out);
        assert_eq!(out, "<%!-- a --%>\n<%!-- b --%>");
        toggle_comments(&out, CommentStyle::Heex, &mut back);
        assert_eq!(back, "a\nb");
        // A line holding a comment inside it can't be wrapped either: it stays.
        let left = toggle_comments("<p><%!-- x --%></p>\n  <b/>", CommentStyle::Heex, &mut out);
        assert_eq!(
            (out.as_str(), left),
            ("<p><%!-- x --%></p>\n  <%!-- <b/> --%>", 1)
        );
        toggle_comments(&out, CommentStyle::Heex, &mut back);
        assert_eq!(back, "<p><%!-- x --%></p>\n  <b/>");
        let left = toggle_comments("<p>a --%> b</p>", CommentStyle::Heex, &mut out);
        assert_eq!((out.as_str(), left), ("<p>a --%> b</p>", 1));
        // No spaces inside: still unwrapped.
        toggle_comments("<%!--a--%>", CommentStyle::Heex, &mut out);
        assert_eq!(out, "a");
        // Overlapping markers are not a comment, and their `--%>` would end one: left.
        toggle_comments("<%!--%>", CommentStyle::Heex, &mut out);
        assert_eq!(out, "<%!--%>");
    }

    /// Hardening U (ADR 1224): a line that starts with a comment and ends with another is
    /// not one comment. Its first `--%>` ends the first, so unwrapping it as one gave
    /// `a --%> <p>x</p> <%!-- b`, broken markup. Such a line holds a `--%>` that isn't its
    /// end, so it is left alone, as a line with a comment inside is.
    #[test]
    fn two_comments_around_markup_are_not_one_comment() {
        let mut out = String::new();
        let line = "<%!-- a --%> <p>x</p> <%!-- b --%>";
        let left = toggle_comments(line, CommentStyle::Heex, &mut out);
        assert_eq!((out.as_str(), left), (line, 1));
        // With a line to comment: that one is wrapped, the two-comment line stays.
        let lines = "  <%!-- a --%> <p>x</p> <%!-- b --%>\r\n  <b/>";
        let left = toggle_comments(lines, CommentStyle::Heex, &mut out);
        assert_eq!(
            (out.as_str(), left),
            (
                "  <%!-- a --%> <p>x</p> <%!-- b --%>\r\n  <%!-- <b/> --%>",
                1
            )
        );
        let mut back = String::new();
        toggle_comments(&out, CommentStyle::Heex, &mut back);
        assert_eq!(back, lines);
        // One whole comment holding `<%!--` again (no nesting, so it ends at its end): a
        // comment.
        toggle_comments("<%!-- a <%!-- b --%>", CommentStyle::Heex, &mut out);
        assert_eq!(out, "a <%!-- b");
        // Two comments side by side, nothing between.
        let two = "<%!-- a --%><%!-- b --%>";
        let left = toggle_comments(two, CommentStyle::Heex, &mut out);
        assert_eq!((out.as_str(), left), (two, 1));
    }

    /// ZED-06: inside a `~H` sigil the style is HEEx; the Elixir around it keeps `#`.
    #[test]
    fn comment_style_follows_the_sigil() {
        let src = "def render(a) do\n  ~H\"\"\"\n  <div>x</div>\n  \"\"\"\nend\n~H\"<p/>\"\n";
        let at = |s: &str| src.find(s).unwrap();
        assert_eq!(comment_style_at(src, at("def"), false), CommentStyle::Hash);
        assert_eq!(comment_style_at(src, at("~H"), false), CommentStyle::Hash);
        assert_eq!(
            comment_style_at(src, at("<div>"), false),
            CommentStyle::Heex
        );
        assert_eq!(
            comment_style_at(src, at("\"\"\"\nend"), false),
            CommentStyle::Hash
        );
        assert_eq!(comment_style_at(src, at("end"), false), CommentStyle::Hash);
        assert_eq!(comment_style_at(src, at("def"), true), CommentStyle::Heex);
    }
}
