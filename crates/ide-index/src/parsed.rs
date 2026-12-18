//! An open document: text, incremental tree-sitter tree, line index and extracted symbols.

use tree_sitter::{InputEdit, Parser, Tree};

use crate::extract::{Extractor, FileSymbols, NONE, TestKind};
use crate::grammar::Grammar;
use crate::reextract::{self, Dirty};
use crate::span::{LineIndex, Pos, Span};

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One text replacement: bytes `start..old_end` of the current text become `new_text`.
///
/// Invariants (checked, panics otherwise): `start <= old_end <= text.len()`, both on UTF-8
/// character boundaries.
#[derive(Clone, Copy, Debug)]
pub struct TextEdit<'a> {
    /// First replaced byte.
    pub start: usize,
    /// One past the last replaced byte.
    pub old_end: usize,
    /// Replacement text.
    pub new_text: &'a str,
}

/// An Elixir document kept parsed under edits.
///
/// Invariants: `tree` is the parse of exactly `text`; `symbols` is the extraction of `tree`;
/// `lines` indexes `text`. Every method that changes the text restores all three before
/// returning, so readers never see a stale tree. Not `Sync`-shared: own one per document and
/// move it to a worker thread if needed (it is `Send`).
pub struct ParsedFile {
    text: String,
    parser: Parser,
    tree: Tree,
    lines: LineIndex,
    symbols: FileSymbols,
    extractor: Extractor,
    version: u64,
    id: u64,
    stale: bool,
    /// The tree `symbols` came from, edited along with every edit since (ADR 0201). `None`
    /// until the first reparse after an extraction: until then `tree` is that tree (the
    /// replaced tree is kept here instead of being dropped, so this costs no allocation).
    ext_tree: Option<Tree>,
    /// Line count of the text `symbols` came from.
    ext_lines: u32,
    /// What changed since `symbols` were extracted; `None` if nothing did.
    dirty: Option<Dirty>,
    /// Symbol refreshes done edit-locally / in full (tests and benches).
    refreshes: (u64, u64),
}

impl std::fmt::Debug for ParsedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedFile")
            .field("len", &self.text.len())
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Kind of an [`OutlineItem`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutlineKind {
    /// `defmodule`.
    Module,
    /// `defprotocol`.
    Protocol,
    /// `defimpl`.
    Impl,
    /// Public function (`def`, `defdelegate`).
    Function,
    /// Private function (`defp`).
    PrivateFunction,
    /// `defmacro`/`defmacrop`/`defguard`/`defguardp`.
    Macro,
    /// `@type`/`@typep`/`@opaque`.
    Type,
    /// `@callback`/`@macrocallback`.
    Callback,
    /// ExUnit `describe`.
    Describe,
    /// ExUnit `test`.
    Test,
}

/// One row of a document outline, flattened in source order.
///
/// Invariants: rows are sorted by `span.start_byte`; `depth` is 0 for top-level modules and
/// increases by one per level of nesting; `index` points into the [`FileSymbols`] vector that
/// matches `kind` (modules, functions, attributes or tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutlineItem {
    /// What the row is.
    pub kind: OutlineKind,
    /// Nesting depth for indentation.
    pub depth: u16,
    /// Name as written (for modules, the alias as written; for tests, the string content).
    pub name: Span,
    /// Arity for functions (min..=max with defaults); 0 otherwise.
    pub arity_min: u8,
    /// Maximum arity; equal to `arity_min` without default arguments.
    pub arity_max: u8,
    /// Whole item range, for folding and "reveal".
    pub span: Span,
    /// Index into the matching [`FileSymbols`] vector.
    pub index: u32,
}

impl ParsedFile {
    /// Parses `text` from scratch.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let mut parser = Parser::new();
        parser
            .set_language(&Grammar::get().elixir)
            .expect("bundled tree-sitter-elixir grammar is ABI-compatible");
        let tree = parser
            .parse(text.as_bytes(), None)
            .expect("parse without timeout or cancellation always returns a tree");
        let mut extractor = Extractor::new();
        let mut symbols = FileSymbols::default();
        extractor.extract(&tree, text.as_bytes(), &mut symbols);
        let lines = LineIndex::new(&text);
        Self {
            ext_lines: lines.line_count() as u32,
            ext_tree: None,
            dirty: None,
            refreshes: (0, 0),
            lines,
            text,
            parser,
            tree,
            symbols,
            extractor,
            version: 0,
            stale: false,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// The current text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Text covered by `span` (empty if out of bounds).
    pub fn slice(&self, span: Span) -> &str {
        self.text.get(span.bytes()).unwrap_or("")
    }

    /// The tree-sitter tree for the current text.
    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// Extracted symbols. Current unless a `*_deferred` edit left them stale (see
    /// [`ParsedFile::symbols_stale`]); positions in stale symbols refer to the older text.
    pub fn symbols(&self) -> &FileSymbols {
        &self.symbols
    }

    /// The line index for the current text.
    pub fn lines(&self) -> &LineIndex {
        &self.lines
    }

    /// Process-unique identity of this document (caches key on `(id, version)`).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Incremented by every edit.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Position of a byte offset.
    pub fn pos(&self, byte: usize) -> Pos {
        self.lines.pos(byte as u32)
    }

    /// True if the parse contains syntax errors (the tree is still usable).
    pub fn has_errors(&self) -> bool {
        self.tree.root_node().has_error()
    }

    /// Replaces bytes `start..old_end` with `new_text`, reparses incrementally and
    /// re-extracts symbols.
    pub fn edit(&mut self, start: usize, old_end: usize, new_text: &str) {
        self.apply_one(start, old_end, new_text);
        self.reparse();
    }

    /// Like [`ParsedFile::edit`] but only reparses: the tree (and so highlighting) is
    /// current, symbols are left stale until [`ParsedFile::refresh_symbols`]. For large files
    /// (extraction is ~0.3 µs per line: 15 ms at 50k lines, 0.5 ms at 3k): reparse on every
    /// keystroke, refresh symbols when typing pauses or the outline is shown.
    pub fn edit_deferred(&mut self, start: usize, old_end: usize, new_text: &str) {
        self.apply_one(start, old_end, new_text);
        self.reparse_tree();
        self.stale = true;
    }

    /// True after a `*_deferred` edit until [`ParsedFile::refresh_symbols`].
    pub fn symbols_stale(&self) -> bool {
        self.stale
    }

    /// Re-extracts symbols if stale (no-op otherwise). When every edit since the last
    /// extraction lies inside one function or test body, only spans are shifted (ADR 0201).
    pub fn refresh_symbols(&mut self) {
        if self.stale {
            self.update_symbols();
        }
    }

    /// Applies several edits in order (each against the text left by the previous one), then
    /// reparses once. Cheaper than calling [`ParsedFile::edit`] per edit for multi-cursor or
    /// formatter changes.
    pub fn edit_many(&mut self, edits: &[TextEdit<'_>]) {
        if edits.is_empty() {
            return;
        }
        for e in edits {
            self.apply_one(e.start, e.old_end, e.new_text);
        }
        self.reparse();
    }

    /// Like [`ParsedFile::edit_many`] but only reparses (symbols left stale until
    /// [`ParsedFile::refresh_symbols`]), for multi-cursor changes in large files.
    pub fn edit_many_deferred(&mut self, edits: &[TextEdit<'_>]) {
        if edits.is_empty() {
            return;
        }
        for e in edits {
            self.apply_one(e.start, e.old_end, e.new_text);
        }
        self.reparse_tree();
        self.stale = true;
    }

    /// Replaces the whole text and parses from scratch (file reload).
    pub fn set_text(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        self.lines.rebuild(&self.text);
        self.version += 1;
        self.tree = self
            .parser
            .parse(self.text.as_bytes(), None)
            .expect("parse without timeout or cancellation always returns a tree");
        self.extract_all();
    }

    #[doc(hidden)]
    /// Test hook: how many symbol refreshes after edits were edit-local and how many full
    /// (ADR 0201).
    pub fn refresh_counts(&self) -> (u64, u64) {
        self.refreshes
    }

    /// Full extraction; resets the edit-local state.
    fn extract_all(&mut self) {
        self.extractor
            .extract(&self.tree, self.text.as_bytes(), &mut self.symbols);
        self.ext_tree = None;
        self.ext_lines = self.lines.line_count() as u32;
        self.dirty = None;
        self.stale = false;
    }

    /// Brings `symbols` up to date with `tree`: edit-local if possible, else in full.
    fn update_symbols(&mut self) {
        let Some(d) = self.dirty else {
            // Nothing changed since the extraction.
            self.stale = false;
            return;
        };
        if let Some(old) = &self.ext_tree
            && reextract::refresh(
                old,
                &self.tree,
                self.text.as_bytes(),
                &self.lines,
                self.ext_lines,
                d,
                &mut self.symbols,
            )
        {
            self.ext_tree = None;
            self.ext_lines = self.lines.line_count() as u32;
            self.dirty = None;
            self.stale = false;
            self.refreshes.0 += 1;
            return;
        }
        self.refreshes.1 += 1;
        self.extract_all();
    }

    fn apply_one(&mut self, start: usize, old_end: usize, new_text: &str) {
        assert!(
            start <= old_end
                && old_end <= self.text.len()
                && self.text.is_char_boundary(start)
                && self.text.is_char_boundary(old_end),
            "edit {start}..{old_end} out of bounds or not on a char boundary (len {})",
            self.text.len()
        );
        let start_pos = self.lines.pos(start as u32);
        let old_end_pos = self.lines.pos(old_end as u32);
        self.text.replace_range(start..old_end, new_text);
        self.lines
            .apply_edit(start as u32, old_end as u32, new_text);
        let new_end = start + new_text.len();
        let new_end_pos = self.lines.pos(new_end as u32);
        let edit = InputEdit {
            start_byte: start,
            old_end_byte: old_end,
            new_end_byte: new_end,
            start_position: start_pos.to_point(),
            old_end_position: old_end_pos.to_point(),
            new_end_position: new_end_pos.to_point(),
        };
        self.tree.edit(&edit);
        if let Some(t) = &mut self.ext_tree {
            t.edit(&edit);
        }
        self.dirty = Some(Dirty::add(
            self.dirty,
            start as u32,
            old_end as u32,
            new_text.len() as u32,
        ));
        self.version += 1;
    }

    /// Reparses only; symbols are updated by [`ParsedFile::reparse`].
    fn reparse_tree(&mut self) {
        let new_tree = self
            .parser
            .parse(self.text.as_bytes(), Some(&self.tree))
            .expect("parse without timeout or cancellation always returns a tree");
        let old = std::mem::replace(&mut self.tree, new_tree);
        if self.ext_tree.is_none() {
            // `old` is the tree the symbols came from, edited since.
            self.ext_tree = Some(old);
        }
    }

    fn reparse(&mut self) {
        self.reparse_tree();
        self.update_symbols();
    }

    /// Human-readable dump of all extracted facts (golden-test format; see [`crate::dump`]).
    pub fn dump(&self) -> String {
        crate::dump::dump(&self.text, &self.symbols)
    }

    /// Builds the outline into `out` (cleared first): modules, functions, types, callbacks,
    /// describes and tests, in source order with nesting depth. `@spec`s are omitted (they
    /// annotate a function already listed).
    pub fn outline_into(&self, out: &mut Vec<OutlineItem>) {
        outline_into(&self.symbols, out);
    }

    /// Convenience wrapper over [`ParsedFile::outline_into`] that allocates a new vector.
    pub fn outline(&self) -> Vec<OutlineItem> {
        let mut v = Vec::new();
        self.outline_into(&mut v);
        v
    }

    #[doc(hidden)]
    /// Benchmark hook: re-runs the full extraction on the current tree.
    pub fn bench_reextract(&mut self) {
        self.extract_all();
    }
}

/// Outline for any [`FileSymbols`] (see [`ParsedFile::outline_into`]).
pub fn outline_into(s: &FileSymbols, out: &mut Vec<OutlineItem>) {
    use crate::extract::{AttrKind, DefKind, ModuleKind};
    out.clear();
    let module_depth = |mut m: u32| {
        let mut d = 0u16;
        while m != NONE {
            m = s.modules[m as usize].parent;
            d += 1;
        }
        d
    };
    for (i, m) in s.modules.iter().enumerate() {
        out.push(OutlineItem {
            kind: match m.kind {
                ModuleKind::Module => OutlineKind::Module,
                ModuleKind::Protocol => OutlineKind::Protocol,
                ModuleKind::Impl => OutlineKind::Impl,
            },
            depth: module_depth(m.parent),
            name: m.name,
            arity_min: 0,
            arity_max: 0,
            span: m.span,
            index: i as u32,
        });
    }
    for (i, f) in s.functions.iter().enumerate() {
        out.push(OutlineItem {
            kind: match f.kind {
                DefKind::Def | DefKind::Defdelegate => OutlineKind::Function,
                DefKind::Defp => OutlineKind::PrivateFunction,
                _ => OutlineKind::Macro,
            },
            depth: module_depth(f.module),
            name: f.name,
            arity_min: f.arity_min,
            arity_max: f.arity_max,
            span: f.span,
            index: i as u32,
        });
    }
    for (i, a) in s.attributes.iter().enumerate() {
        let kind = match a.kind {
            AttrKind::Spec => continue,
            AttrKind::Callback | AttrKind::Macrocallback => OutlineKind::Callback,
            AttrKind::Type | AttrKind::Typep | AttrKind::Opaque => OutlineKind::Type,
        };
        out.push(OutlineItem {
            kind,
            depth: module_depth(a.module),
            name: a.name,
            arity_min: a.arity,
            arity_max: a.arity,
            span: a.span,
            index: i as u32,
        });
    }
    for (i, t) in s.tests.iter().enumerate() {
        let depth = module_depth(t.module) + u16::from(t.parent != NONE);
        out.push(OutlineItem {
            kind: match t.kind {
                TestKind::Describe => OutlineKind::Describe,
                TestKind::Test => OutlineKind::Test,
            },
            depth,
            name: t.name,
            arity_min: 0,
            arity_max: 0,
            span: t.span,
            index: i as u32,
        });
    }
    // Unstable sort (no scratch allocation); ties broken by depth so parents come first.
    out.sort_unstable_by_key(|o| (o.span.start_byte, o.depth));
}
