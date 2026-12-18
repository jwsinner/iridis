//! Syntax highlighting for a visible byte range, from tree-sitter-elixir's bundled
//! `highlights.scm` (ADR 0009).
//!
//! The highlighter runs the query only over the requested range, resolves overlapping
//! captures the way `tree-sitter-highlight` does (the innermost node wins; for the same node
//! the later pattern wins), and returns flat, sorted, non-overlapping spans. Buffers are reused
//! across calls, so steady-state highlighting allocates nothing on the Rust side.

use std::ops::Range;
use std::sync::OnceLock;

use tree_sitter::{Query, QueryCursor, StreamingIterator, Tree};

use crate::grammar::Grammar;
use crate::parsed::ParsedFile;

/// What a highlighted span is, for theme lookup.
///
/// The set is deliberately small and stable; themes map each variant to a style. `Plain`
/// never appears in output spans (unhighlighted text has no span).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum HighlightKind {
    /// Unstyled text (never emitted; used internally for interpolation contents).
    Plain = 0,
    /// `def`, `do`, `end`, `fn`, `when`, `case`, ...
    Keyword,
    /// Function name at a definition or call site.
    Function,
    /// Module alias (`Enum`, `MyApp.Repo`).
    Module,
    /// Atom or keyword key (`:ok`, `key:`).
    Atom,
    /// String or charlist.
    String,
    /// Escape sequence inside a string (`\n`).
    StringEscape,
    /// Sigil other than `~s`/`~r` (its delimiters and content).
    Sigil,
    /// `~r` regex sigil.
    Regex,
    /// Comment.
    Comment,
    /// `@moduledoc`/`@doc`/`@typedoc` text.
    DocComment,
    /// Integer or float.
    Number,
    /// `true`, `false`, `nil`, char literals, `__MODULE__` and friends.
    Constant,
    /// Operator (`|>`, `=`, `++`, `&`).
    Operator,
    /// Variable.
    Variable,
    /// Variable starting with `_`.
    UnusedVariable,
    /// Module attribute (`@impl`, `@spec`).
    Attribute,
    /// Map/struct field access (`user.name`).
    Property,
    /// Brackets and delimiters.
    Punctuation,
    /// `#{` and `}` around interpolation.
    Interpolation,
}

impl HighlightKind {
    /// All variants, for building theme tables.
    pub const ALL: [HighlightKind; 20] = [
        HighlightKind::Plain,
        HighlightKind::Keyword,
        HighlightKind::Function,
        HighlightKind::Module,
        HighlightKind::Atom,
        HighlightKind::String,
        HighlightKind::StringEscape,
        HighlightKind::Sigil,
        HighlightKind::Regex,
        HighlightKind::Comment,
        HighlightKind::DocComment,
        HighlightKind::Number,
        HighlightKind::Constant,
        HighlightKind::Operator,
        HighlightKind::Variable,
        HighlightKind::UnusedVariable,
        HighlightKind::Attribute,
        HighlightKind::Property,
        HighlightKind::Punctuation,
        HighlightKind::Interpolation,
    ];

    /// Stable lowercase name, for theme files and debugging.
    pub fn name(self) -> &'static str {
        match self {
            HighlightKind::Plain => "plain",
            HighlightKind::Keyword => "keyword",
            HighlightKind::Function => "function",
            HighlightKind::Module => "module",
            HighlightKind::Atom => "atom",
            HighlightKind::String => "string",
            HighlightKind::StringEscape => "string.escape",
            HighlightKind::Sigil => "sigil",
            HighlightKind::Regex => "regex",
            HighlightKind::Comment => "comment",
            HighlightKind::DocComment => "comment.doc",
            HighlightKind::Number => "number",
            HighlightKind::Constant => "constant",
            HighlightKind::Operator => "operator",
            HighlightKind::Variable => "variable",
            HighlightKind::UnusedVariable => "variable.unused",
            HighlightKind::Attribute => "attribute",
            HighlightKind::Property => "property",
            HighlightKind::Punctuation => "punctuation",
            HighlightKind::Interpolation => "interpolation",
        }
    }

    fn from_u8(v: u8) -> Self {
        Self::ALL[v as usize]
    }

    /// Maps a `highlights.scm` capture name; `None` for helper captures (`@__name__`).
    fn from_capture(name: &str) -> Option<Self> {
        if name.starts_with('_') || name.contains(".__") {
            return None;
        }
        // Most specific prefixes first.
        const TABLE: &[(&str, HighlightKind)] = &[
            ("string.special.symbol", HighlightKind::Atom),
            ("string.regex", HighlightKind::Regex),
            ("string.special", HighlightKind::Sigil),
            ("string.escape", HighlightKind::StringEscape),
            ("string", HighlightKind::String),
            ("comment.doc", HighlightKind::DocComment),
            ("comment.unused", HighlightKind::UnusedVariable),
            ("comment", HighlightKind::Comment),
            ("keyword", HighlightKind::Keyword),
            ("function", HighlightKind::Function),
            ("module", HighlightKind::Module),
            ("number", HighlightKind::Number),
            ("constant", HighlightKind::Constant),
            ("operator", HighlightKind::Operator),
            ("variable", HighlightKind::Variable),
            ("attribute", HighlightKind::Attribute),
            ("property", HighlightKind::Property),
            ("punctuation.special", HighlightKind::Interpolation),
            ("punctuation", HighlightKind::Punctuation),
            ("embedded", HighlightKind::Plain),
        ];
        TABLE
            .iter()
            .find(|(p, _)| name == *p || (name.starts_with(p) && name.as_bytes()[p.len()] == b'.'))
            .map(|&(_, k)| k)
    }
}

/// A highlighted byte range of the document.
///
/// Invariants: `start < end`; spans returned by one call are sorted, non-overlapping and lie
/// inside the requested range; `kind` is never [`HighlightKind::Plain`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    /// First byte.
    pub start: u32,
    /// One past the last byte.
    pub end: u32,
    /// Style class.
    pub kind: HighlightKind,
}

struct HighlightQuery {
    query: Query,
    kinds: Vec<Option<HighlightKind>>,
}

fn highlight_query() -> &'static HighlightQuery {
    static Q: OnceLock<HighlightQuery> = OnceLock::new();
    Q.get_or_init(|| {
        let query = Query::new(&Grammar::get().elixir, tree_sitter_elixir::HIGHLIGHTS_QUERY)
            .expect("bundled highlights.scm compiles against its own grammar");
        let kinds = query
            .capture_names()
            .iter()
            .map(|n| HighlightKind::from_capture(n))
            .collect();
        HighlightQuery { query, kinds }
    })
}

#[derive(Clone, Copy)]
struct Cap {
    node_start: u32,
    node_end: u32,
    pattern: u32,
    start: u32,
    end: u32,
    kind: u8,
}

/// Reusable highlighter. One per thread (or per editor view); cheap to create after the first
/// (the compiled query is shared process-wide).
pub struct Highlighter {
    cursor: QueryCursor,
    caps: Vec<Cap>,
    paint: Vec<u8>,
}

impl std::fmt::Debug for Highlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Highlighter").finish_non_exhaustive()
    }
}

impl Default for Highlighter {
    fn default() -> Self {
        Self::new()
    }
}

impl Highlighter {
    /// Creates a highlighter. The first call in a process compiles the query (~ms).
    pub fn new() -> Self {
        highlight_query();
        Self {
            cursor: QueryCursor::new(),
            caps: Vec::new(),
            paint: Vec::new(),
        }
    }

    /// Highlights `range` of `file` into `out` (cleared first). Pass only the visible range
    /// (plus a small margin); cost scales with the range, not the file.
    pub fn highlight(
        &mut self,
        file: &ParsedFile,
        range: Range<usize>,
        out: &mut Vec<HighlightSpan>,
    ) {
        self.highlight_tree(file.tree(), file.text().as_bytes(), range, out);
    }

    /// Like [`Highlighter::highlight`] for a tree parsed elsewhere from `src`.
    pub fn highlight_tree(
        &mut self,
        tree: &Tree,
        src: &[u8],
        range: Range<usize>,
        out: &mut Vec<HighlightSpan>,
    ) {
        out.clear();
        let r0 = range.start.min(src.len());
        let r1 = range.end.min(src.len());
        if r0 >= r1 {
            return;
        }
        let hq = highlight_query();
        self.caps.clear();
        self.cursor.set_byte_range(r0..r1);
        let mut it = self.cursor.captures(&hq.query, tree.root_node(), src);
        while let Some((m, i)) = it.next() {
            let c = m.captures()[*i];
            let Some(kind) = hq.kinds[c.index as usize] else {
                continue;
            };
            let ns = c.node.start_byte();
            let ne = c.node.end_byte();
            let s = ns.max(r0);
            let e = ne.min(r1);
            if s >= e {
                continue;
            }
            self.caps.push(Cap {
                node_start: ns as u32,
                node_end: ne as u32,
                pattern: m.pattern_index as u32,
                start: (s - r0) as u32,
                end: (e - r0) as u32,
                kind: kind as u8,
            });
        }
        // Outer nodes first, then inner; same node: earlier pattern first. Painting in this
        // order makes inner nodes and later patterns win.
        self.caps
            .sort_unstable_by_key(|c| (c.node_start, std::cmp::Reverse(c.node_end), c.pattern));
        self.paint.clear();
        self.paint.resize(r1 - r0, 0);
        for c in &self.caps {
            self.paint[c.start as usize..c.end as usize].fill(c.kind);
        }
        let mut i = 0;
        let n = self.paint.len();
        while i < n {
            let k = self.paint[i];
            let mut j = i + 1;
            while j < n && self.paint[j] == k {
                j += 1;
            }
            if k != 0 {
                out.push(HighlightSpan {
                    start: (r0 + i) as u32,
                    end: (r0 + j) as u32,
                    kind: HighlightKind::from_u8(k),
                });
            }
            i = j;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(String, &'static str)> {
        let f = ParsedFile::new(src);
        let mut h = Highlighter::new();
        let mut out = Vec::new();
        h.highlight(&f, 0..src.len(), &mut out);
        out.iter()
            .map(|s| {
                (
                    src[s.start as usize..s.end as usize].to_owned(),
                    s.kind.name(),
                )
            })
            .collect()
    }

    #[test]
    fn basic_classes() {
        let k = kinds("defmodule A do\n  def f(x), do: Enum.map(x, &(&1 + 1)) # hi\nend\n");
        let has = |t: &str, n: &str| k.iter().any(|(a, b)| a == t && *b == n);
        assert!(has("defmodule", "keyword"), "{k:?}");
        assert!(has("A", "module"), "{k:?}");
        assert!(has("f", "function"), "{k:?}");
        assert!(has("map", "function"), "{k:?}");
        assert!(has("Enum", "module"), "{k:?}");
        assert!(has("# hi", "comment"), "{k:?}");
        assert!(has("do: ", "atom"), "{k:?}");
        assert!(has("end", "keyword"), "{k:?}");
    }

    #[test]
    fn interpolation_and_sigils() {
        let k = kinds("x = \"a#{b}c\"\ny = ~r/x+/\nz = ~s(q)\n@doc \"d\"\n");
        let has = |t: &str, n: &str| k.iter().any(|(a, b)| a == t && *b == n);
        assert!(has("\"a", "string"), "{k:?}");
        assert!(has("#{", "interpolation"), "{k:?}");
        assert!(has("b", "variable"), "{k:?}");
        assert!(has("~r/x+/", "regex"), "{k:?}");
        assert!(has("~s(q)", "string"), "{k:?}");
        assert!(has("\"d\"", "comment.doc"), "{k:?}");
    }

    #[test]
    fn range_is_respected() {
        let src = "def a, do: 1\ndef b, do: 2\n";
        let f = ParsedFile::new(src);
        let mut h = Highlighter::new();
        let mut out = Vec::new();
        h.highlight(&f, 13..src.len(), &mut out);
        assert!(!out.is_empty());
        assert!(out.iter().all(|s| s.start >= 13));
        for w in out.windows(2) {
            assert!(w[0].end <= w[1].start);
        }
    }
}
