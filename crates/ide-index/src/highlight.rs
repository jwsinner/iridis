//! Syntax highlighting for a visible byte range, as tree-sitter-elixir's bundled
//! `highlights.scm` classifies it (ADR 0009), without compiling that query (ADR 0330).
//!
//! The highlighter walks only the nodes intersecting the requested range, applies the
//! query's patterns written as Rust rules ([`rules`]), resolves overlapping captures the way
//! `tree-sitter-highlight` does (the innermost node wins; for the same node the later pattern
//! wins), and returns flat, sorted, non-overlapping spans. Buffers and the tree cursor are
//! reused across calls, so steady-state highlighting allocates nothing.

use std::ops::Range;
use std::sync::OnceLock;

use tree_sitter::{Node, Parser, Tree, TreeCursor};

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
    /// HEEx tag or slot name (`div`, `:inner_block`).
    Tag,
}

impl HighlightKind {
    /// All variants, for building theme tables.
    pub const ALL: [HighlightKind; 21] = [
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
        HighlightKind::Tag,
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
            HighlightKind::Tag => "tag",
        }
    }

    fn from_u8(v: u8) -> Self {
        Self::ALL[v as usize]
    }

    /// Maps a `highlights.scm` capture name; `None` for helper captures (`@__name__`).
    #[cfg(test)]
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
            ("tag", HighlightKind::Tag),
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

mod rules;

#[cfg(test)]
mod oracle;
#[cfg(test)]
mod oracle_tests;

fn tables() -> &'static rules::Tables {
    static T: OnceLock<rules::Tables> = OnceLock::new();
    T.get_or_init(|| {
        let g = Grammar::get();
        rules::Tables::build(&g.elixir, &g.heex)
    })
}

/// Builds the grammar handles and the highlighter's node-kind tables if no highlighter has
/// yet: a few µs (ADR 0330; until P-05 this compiled tree-sitter queries, ~95 ms). Idempotent
/// and thread-safe; [`Highlighter::new`] does it too.
pub fn prepare_highlighting() {
    tables();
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

/// A parsed `~H` region, valid for one (file id, version).
struct HeexTree {
    start: u32,
    end: u32,
    tree: Tree,
}

/// A tree cursor kept across calls, so walking a tree allocates nothing in steady state
/// (tree-sitter allocates a cursor's node stack when the cursor is created; `reset` keeps it).
#[derive(Default)]
struct CursorSlot(Option<TreeCursor<'static>>);

impl CursorSlot {
    /// The cursor, reset to `root`.
    fn at<'a, 't>(&'a mut self, root: Node<'t>) -> &'a mut TreeCursor<'t> {
        let c = self.0.get_or_insert_with(|| {
            // SAFETY: the lifetime is only a marker (a `TreeCursor` is tree-sitter's
            // `TSTreeCursor`: a tree pointer and a node stack). The stored cursor is never used
            // before `reset` below points it at the current tree, and dropping it only frees
            // its stack (`ts_tree_cursor_delete` does not read the tree).
            unsafe { std::mem::transmute::<TreeCursor<'t>, TreeCursor<'static>>(root.walk()) }
        });
        // SAFETY: `reset` (`ts_tree_cursor_init`) overwrites the tree pointer and clears the
        // stack without reading the previous tree, so from here on the cursor refers only to
        // `root`'s tree. The returned borrow is bounded by `'t` (`TreeCursor<'t>: 'a`), so it
        // cannot be used after that tree is gone.
        let c =
            unsafe { std::mem::transmute::<&mut TreeCursor<'static>, &'a mut TreeCursor<'t>>(c) };
        c.reset(root);
        c
    }
}

/// `~H` templates larger than this keep the sigil's string colouring (IEX-05, ADR 1155).
/// Their layer is reparsed whole on every edit, about 80 µs per KiB on the UI thread
/// (5 ms here, ≈ 1,600 lines of markup); bigger templates would cost frames per keystroke.
pub const HEEX_MAX_BYTES: usize = 64 << 10;

/// Reusable highlighter. One per thread (or per editor view); cheap to create (the
/// node-kind tables are built once per process, in microseconds).
///
/// Highlighting needs no tree-sitter query (ADR 0330): `highlights.scm` of tree-sitter-elixir
/// and tree-sitter-heex are reproduced as rules over the tree, with identical output.
/// `~H` regions are highlighted with tree-sitter-heex (tags, attributes, components) on top
/// of the Elixir layer. Their trees are cached per file version, so steady-state frames do
/// not reparse templates; Elixir expressions inside `{...}` are left unstyled for now.
pub struct Highlighter {
    cursor: CursorSlot,
    caps: Vec<Cap>,
    paint: Vec<u8>,
    heex_parser: Parser,
    heex_key: (u64, u64),
    heex_trees: Vec<HeexTree>,
    regions: Vec<crate::extract::HeexRegion>,
    has_heex: ((u64, u64), bool),
    /// Test-only: produce captures with the real tree-sitter queries instead of the rules.
    #[cfg(test)]
    oracle: Option<oracle::QueryEngine>,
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
    /// Creates a highlighter (a HEEx parser and empty buffers; no query compile).
    pub fn new() -> Self {
        tables();
        let mut heex_parser = Parser::new();
        heex_parser
            .set_language(&Grammar::get().heex)
            .expect("bundled tree-sitter-heex grammar is ABI-compatible");
        Self {
            cursor: CursorSlot::default(),
            caps: Vec::new(),
            paint: Vec::new(),
            heex_parser,
            heex_key: (u64::MAX, u64::MAX),
            heex_trees: Vec::new(),
            regions: Vec::new(),
            has_heex: ((u64::MAX, u64::MAX), false),
            #[cfg(test)]
            oracle: None,
        }
    }

    /// Test-only: a highlighter that runs tree-sitter-elixir's and tree-sitter-heex's
    /// `highlights.scm` through `tree_sitter::Query` (the engine the rules replace, ~95 ms to
    /// compile once per process). The comparison tests use it as the oracle.
    #[cfg(test)]
    fn query_oracle() -> Self {
        let mut h = Self::new();
        h.oracle = Some(oracle::QueryEngine::new());
        h
    }

    /// Highlights `range` of `file` into `out` (cleared first), including `~H` templates.
    /// Pass only the visible range (plus a small margin); cost scales with the range, not the
    /// file.
    pub fn highlight(
        &mut self,
        file: &ParsedFile,
        range: Range<usize>,
        out: &mut Vec<HighlightSpan>,
    ) {
        let src = file.text().as_bytes();
        let (r0, r1) = (range.start.min(src.len()), range.end.min(src.len()));
        if r0 >= r1 {
            out.clear();
            return;
        }
        // Whole-file byte scan once per document version, not per frame.
        let key = (file.id(), file.version());
        if self.has_heex.0 != key {
            self.has_heex = (key, memchr::memmem::find(src, b"~H").is_some());
        }
        self.paint_elixir(file.tree(), src, r0, r1, self.has_heex.1);
        if !self.regions.is_empty() {
            self.paint_heex(file, r0, r1);
        }
        if file.is_interpolated() {
            // An interpolated tree's nodes can end inside a character (ADR 0431): a byte
            // continuing a character takes the kind of the byte before it.
            for i in 1..self.paint.len() {
                if src[r0 + i] & 0xC0 == 0x80 {
                    self.paint[i] = self.paint[i - 1];
                }
            }
        }
        self.emit(r0, out);
    }

    /// Like [`Highlighter::highlight`] for a tree parsed elsewhere from `src` (Elixir layer
    /// only; no `~H` templates).
    pub fn highlight_tree(
        &mut self,
        tree: &Tree,
        src: &[u8],
        range: Range<usize>,
        out: &mut Vec<HighlightSpan>,
    ) {
        let (r0, r1) = (range.start.min(src.len()), range.end.min(src.len()));
        if r0 >= r1 {
            out.clear();
            return;
        }
        self.paint_elixir(tree, src, r0, r1, false);
        self.emit(r0, out);
    }

    /// Sorts `caps` for painting and paints them over `paint` (which starts at `r0`).
    fn paint_caps(caps: &mut [Cap], paint: &mut [u8], r0: usize) {
        // Outer nodes first, then inner; same node: earlier pattern first. Painting in this
        // order makes inner nodes and later patterns win (tree-sitter-highlight semantics).
        caps.sort_unstable_by_key(|c| (c.node_start, std::cmp::Reverse(c.node_end), c.pattern));
        for c in caps.iter() {
            paint[c.start as usize - r0..c.end as usize - r0].fill(c.kind);
        }
    }

    /// Paints the Elixir layer of `r0..r1` and, with `heex`, collects the `~H` regions
    /// overlapping it into `self.regions`.
    fn paint_elixir(&mut self, tree: &Tree, src: &[u8], r0: usize, r1: usize, heex: bool) {
        self.caps.clear();
        self.regions.clear();
        let regions = &mut self.regions;
        let mut on_sigil = |node: Node<'_>| {
            if let Some(h) = crate::extract::heex_region(node, src)
                && (h.content.start_byte as usize) < r1
                && (h.content.end_byte as usize) > r0
                && h.content.start_byte < h.content.end_byte
            {
                regions.push(h);
            }
        };
        let sigils: Option<&mut dyn FnMut(Node<'_>)> =
            if heex { Some(&mut on_sigil) } else { None };
        #[cfg(test)]
        if let Some(o) = self.oracle.as_mut() {
            o.collect_elixir(tree, src, r0, r1, &mut self.caps, sigils);
            self.paint.clear();
            self.paint.resize(r1 - r0, 0);
            Self::paint_caps(&mut self.caps, &mut self.paint, r0);
            return;
        }
        let c = self.cursor.at(tree.root_node());
        rules::collect_elixir(tables(), c, src, r0, r1, &mut self.caps, sigils);
        self.paint.clear();
        self.paint.resize(r1 - r0, 0);
        Self::paint_caps(&mut self.caps, &mut self.paint, r0);
    }

    fn paint_heex(&mut self, file: &ParsedFile, r0: usize, r1: usize) {
        let src = file.text().as_bytes();
        let key = (file.id(), file.version());
        if self.heex_key != key {
            self.heex_trees.clear();
            self.heex_key = key;
        }
        for ri in 0..self.regions.len() {
            let h = self.regions[ri];
            let (cs, ce) = (h.content.start_byte as usize, h.content.end_byte as usize);
            if cs >= r1 || ce <= r0 || cs >= ce || ce - cs > HEEX_MAX_BYTES {
                continue;
            }
            let idx = match self.heex_trees.iter().position(|t| t.start as usize == cs) {
                Some(i) => i,
                None => {
                    let range = tree_sitter::Range {
                        start_byte: cs,
                        end_byte: ce,
                        start_point: h.content.start.to_point(),
                        end_point: h.content.end.to_point(),
                    };
                    if self.heex_parser.set_included_ranges(&[range]).is_err() {
                        continue;
                    }
                    let Some(tree) = self.heex_parser.parse(src, None) else {
                        continue;
                    };
                    self.heex_trees.push(HeexTree {
                        start: cs as u32,
                        end: ce as u32,
                        tree,
                    });
                    self.heex_trees.len() - 1
                }
            };
            let (w0, w1) = (cs.max(r0), ce.min(r1));
            // Template text replaces the sigil colouring; tags and attributes paint on top.
            self.paint[w0 - r0..w1 - r0].fill(HighlightKind::Plain as u8);
            debug_assert!(self.heex_trees[idx].end as usize == ce);
            self.caps.clear();
            let tree = &self.heex_trees[idx].tree;
            #[cfg(test)]
            if let Some(o) = self.oracle.as_mut() {
                o.collect_heex(tree, src, w0, w1, &mut self.caps);
                Self::paint_caps(&mut self.caps, &mut self.paint, r0);
                continue;
            }
            let c = self.cursor.at(tree.root_node());
            rules::collect_heex(tables(), c, w0, w1, &mut self.caps);
            Self::paint_caps(&mut self.caps, &mut self.paint, r0);
        }
    }

    fn emit(&self, r0: usize, out: &mut Vec<HighlightSpan>) {
        out.clear();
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
    fn heex_templates() {
        let k = kinds("def a(assigns) do\n  ~H\"<div class=\\\"x\\\">{@n}</div>\"\nend\n");
        let has = |t: &str, n: &str| k.iter().any(|(a, b)| a == t && *b == n);
        assert!(has("div", "tag"), "{k:?}");
        assert!(has("class", "attribute"), "{k:?}");
        assert!(has("~H\"", "sigil"), "{k:?}");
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
