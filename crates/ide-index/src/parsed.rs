//! An open document: text, incremental tree-sitter tree, line index and extracted symbols.

use std::ops::Range;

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
/// returning, so readers never see a stale tree, with one exception: between
/// [`ParsedFile::edit_disjoint_detached`] and [`ParsedFile::install`] the tree is the last
/// parse moved along with the edits ([`ParsedFile::is_interpolated`], ADR 0431). Not `Sync`-shared: own one per document and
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
    /// A detached reparse is in flight (ADR 0431): `tree` is the last parse moved along
    /// with every edit since (interpolated), not a parse of `text`.
    pending: Option<Pending>,
}

/// The state of a detached reparse.
struct Pending {
    /// `version` when the newest [`Reparse`] was made (an older one installs as stale).
    version: u64,
    /// Edits since then, to replay on its tree.
    since: Vec<InputEdit>,
}

/// A reparse of a [`ParsedFile`]'s text to run on another thread (ADR 0431), made by
/// [`ParsedFile::edit_disjoint_detached`]: a copy of the text and the file's tree moved
/// along with the edits (an O(1) copy), so the parse is incremental. `Send`.
pub struct Reparse {
    text: String,
    tree: Tree,
    /// The edits from `tree`'s text to `text`, last first.
    edits: Vec<InputEdit>,
    /// A tree the file no longer needs, dropped on the worker.
    retired: Option<Tree>,
    version: u64,
    id: u64,
}

/// A finished [`Reparse`], to give back to [`ParsedFile::install`]. What the editor derives
/// from a new parse (folds, the outline) can be computed from it on the worker too.
pub struct Reparsed {
    tree: Tree,
    symbols: FileSymbols,
    text: String,
    version: u64,
    id: u64,
}

impl Reparsed {
    /// The symbols of the reparsed text.
    pub fn symbols(&self) -> &FileSymbols {
        &self.symbols
    }

    /// The reparsed text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// [`ParsedFile::folds_into`] on the new tree.
    pub fn folds_into(&self, lines: std::ops::RangeInclusive<u32>, out: &mut Vec<crate::Fold>) {
        crate::editing::folds_of(&self.tree, lines, out);
    }
}

/// What [`ParsedFile::install`] replaced: the interpolated tree and the old symbols. Freeing
/// a 10k-line tree takes milliseconds, so drop this off the UI thread. `Send`.
#[must_use = "drop it on another thread"]
pub struct Retired {
    _tree: Option<Tree>,
    _symbols: Option<FileSymbols>,
    _reparse: Option<Reparsed>,
}

/// What [`ParsedFile::install`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    /// The tree and symbols are those of the current text.
    Current,
    /// Edits made meanwhile were replayed on the new tree and reparsed incrementally
    /// (symbols are stale until [`ParsedFile::refresh_symbols`]).
    Replayed,
    /// Not installed: a newer reparse is in flight, the text was replaced, or it belongs to
    /// another file.
    Stale,
}

impl Reparse {
    /// Bytes of text this reparse covers.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// True for an empty text.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Parses (incrementally from the moved tree) and extracts symbols. Blocking: run it on
    /// a worker thread.
    pub fn run(self) -> Reparsed {
        drop(self.retired);
        let mut old = self.tree;
        for e in &self.edits {
            old.edit(e);
        }
        let mut parser = new_parser();
        let tree = parser
            .parse(self.text.as_bytes(), Some(&old))
            .expect("parse without timeout or cancellation always returns a tree");
        drop(old);
        let mut symbols = FileSymbols::default();
        Extractor::new().extract(&tree, self.text.as_bytes(), &mut symbols);
        Reparsed {
            tree,
            symbols,
            text: self.text,
            version: self.version,
            id: self.id,
        }
    }
}

fn new_parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&Grammar::get().elixir)
        .expect("bundled tree-sitter-elixir grammar is ABI-compatible");
    parser
}

/// The tree-sitter point after `text` when it starts at `at`.
fn point_after(at: tree_sitter::Point, text: &str) -> tree_sitter::Point {
    match memchr::memrchr(b'\n', text.as_bytes()) {
        Some(last) => tree_sitter::Point {
            row: at.row + memchr::memchr_iter(b'\n', text.as_bytes()).count(),
            column: text.len() - last - 1,
        },
        None => tree_sitter::Point {
            row: at.row,
            column: at.column + text.len(),
        },
    }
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
        let mut parser = new_parser();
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
            pending: None,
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

    /// Incremented by every edit, and when a detached reparse is installed (the tree
    /// changes then: caches keyed on `(id, version)` stay correct).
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
        // While a detached reparse is in flight the tree is interpolated: symbols come with
        // the reparse (`install`).
        if self.stale && self.pending.is_none() {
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
        self.pending = None;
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
        if let Some(p) = &mut self.pending {
            p.since.push(edit);
        }
        self.dirty = Some(Dirty::add(
            self.dirty,
            start as u32,
            old_end as u32,
            new_text.len() as u32,
        ));
        self.version += 1;
    }

    /// Applies disjoint `edits` given in the coordinates of the current text, sorted by
    /// `start` (`edits[i].old_end <= edits[i + 1].start`): the text is rebuilt in one pass
    /// and the line index once, where [`ParsedFile::edit_many`] moves the rest of the text
    /// for each edit. Does not parse. Panics on overlapping, unsorted or out-of-bounds
    /// edits, like `apply_one`.
    fn apply_disjoint(&mut self, edits: &[TextEdit<'_>]) {
        let len = self.text.len();
        let mut at = 0usize;
        let mut grow = 0isize;
        for e in edits {
            assert!(
                at <= e.start
                    && e.start <= e.old_end
                    && e.old_end <= len
                    && self.text.is_char_boundary(e.start)
                    && self.text.is_char_boundary(e.old_end),
                "edit {}..{} unsorted, overlapping, out of bounds or not on a char boundary \
                 (len {len})",
                e.start,
                e.old_end
            );
            at = e.old_end;
            grow += e.new_text.len() as isize - (e.old_end - e.start) as isize;
        }
        // The tree's edits, last first: each one's offsets and positions are still those of
        // the text before the call (only later bytes changed).
        for e in edits.iter().rev() {
            let start_position = self.lines.pos(e.start as u32).to_point();
            let edit = InputEdit {
                start_byte: e.start,
                old_end_byte: e.old_end,
                new_end_byte: e.start + e.new_text.len(),
                start_position,
                old_end_position: self.lines.pos(e.old_end as u32).to_point(),
                new_end_position: point_after(start_position, e.new_text),
            };
            self.tree.edit(&edit);
            if let Some(t) = &mut self.ext_tree {
                t.edit(&edit);
            }
            if let Some(p) = &mut self.pending {
                p.since.push(edit);
            }
            self.dirty = Some(Dirty::add(
                self.dirty,
                e.start as u32,
                e.old_end as u32,
                e.new_text.len() as u32,
            ));
        }
        let mut text = String::with_capacity((len as isize + grow).max(0) as usize);
        let mut at = 0;
        for e in edits {
            text.push_str(&self.text[at..e.start]);
            text.push_str(e.new_text);
            at = e.old_end;
        }
        text.push_str(&self.text[at..]);
        self.text = text;
        self.lines.rebuild(&self.text);
        self.version += 1;
    }

    /// Like [`ParsedFile::edit_many_deferred`] for disjoint edits in the current text's
    /// coordinates, sorted by `start`: one pass over the text instead of one per edit, then
    /// one reparse (symbols left stale).
    pub fn edit_disjoint_deferred(&mut self, edits: &[TextEdit<'_>]) {
        if edits.is_empty() {
            return;
        }
        self.apply_disjoint(edits);
        self.reparse_tree();
        self.stale = true;
    }

    /// Applies disjoint `edits` (as [`ParsedFile::edit_disjoint_deferred`]) without parsing
    /// and returns the reparse to run on another thread (ADR 0431). Until it is installed
    /// the tree is the old one moved along with the edits ([`ParsedFile::is_interpolated`]):
    /// unchanged code keeps its highlighting, folds and context, changed regions are
    /// approximate. Later edits are applied the same way and replayed at `install`.
    ///
    /// `focus` (byte offsets of the current text, e.g. the visible lines) bounds where the
    /// interpolation must be exact: the edits wholly before it are moved into the tree as
    /// one edit, and so are those wholly after it, so a whole-file reformat (thousands of
    /// regions) costs the UI thread a few tree edits; the reparse gets every edit (it runs
    /// them on its worker, on the tree from before the call). `None`: every edit.
    pub fn edit_disjoint_detached(
        &mut self,
        edits: &[TextEdit<'_>],
        focus: Option<Range<usize>>,
    ) -> Reparse {
        // The reparse brings its own symbols: the extraction's tree need not move along. It
        // is dropped on the worker.
        let ext_tree = self.ext_tree.take();
        let len = self.text.len();
        let mut at = 0usize;
        let mut grow = 0isize;
        for e in edits {
            assert!(
                at <= e.start
                    && e.start <= e.old_end
                    && e.old_end <= len
                    && self.text.is_char_boundary(e.start)
                    && self.text.is_char_boundary(e.old_end),
                "edit {}..{} unsorted, overlapping, out of bounds or not on a char boundary \
                 (len {len})",
                e.start,
                e.old_end
            );
            at = e.old_end;
            grow += e.new_text.len() as isize - (e.old_end - e.start) as isize;
        }
        // Every edit, last first, for the worker (positions are those of the text before).
        let fine: Vec<InputEdit> = edits
            .iter()
            .rev()
            .map(|e| {
                let start_position = self.lines.pos(e.start as u32).to_point();
                InputEdit {
                    start_byte: e.start,
                    old_end_byte: e.old_end,
                    new_end_byte: e.start + e.new_text.len(),
                    start_position,
                    old_end_position: self.lines.pos(e.old_end as u32).to_point(),
                    new_end_position: point_after(start_position, e.new_text),
                }
            })
            .collect();
        let before_tree = self.tree.clone();
        let mut text = String::with_capacity((len as isize + grow).max(0) as usize);
        let mut at = 0;
        for e in edits {
            text.push_str(&self.text[at..e.start]);
            text.push_str(e.new_text);
            at = e.old_end;
        }
        text.push_str(&self.text[at..]);
        // This thread's tree: the edits inside `focus` one by one, exactly. Each run of
        // edits wholly before or after it becomes one small edit at the run's end that moves
        // what follows by the run's change in bytes and rows (an edit spanning the run would
        // make tree-sitter visit every node in it). Code inside a run is interpolated
        // approximately until the reparse lands; it is outside `focus`.
        let (lo, hi) = match &focus {
            Some(f) => (
                edits.partition_point(|e| e.old_end <= f.start),
                edits.partition_point(|e| e.start < f.end),
            ),
            None => (0, edits.len()),
        };
        let hi = hi.max(lo);
        // (old start, old end, new length, exact) in the text before, ascending.
        let mut moves: Vec<(usize, usize, usize, bool)> = Vec::with_capacity(hi - lo + 2);
        let run = |r: &[TextEdit<'_>]| {
            let (s0, s1) = (r[0].start, r[r.len() - 1].old_end);
            let d: isize = r
                .iter()
                .map(|e| e.new_text.len() as isize - (e.old_end - e.start) as isize)
                .sum();
            (s0, s1, ((s1 - s0) as isize + d) as usize, false)
        };
        if lo > 0 {
            moves.push(run(&edits[..lo]));
        }
        moves.extend(
            edits[lo..hi]
                .iter()
                .map(|e| (e.start, e.old_end, e.new_text.len(), true)),
        );
        if hi < edits.len() {
            moves.push(run(&edits[hi..]));
        }
        let mut grown = 0isize;
        let mut placed: Vec<(usize, usize, usize, bool, usize)> = Vec::with_capacity(moves.len());
        for &(s0, s1, n, exact) in &moves {
            placed.push((s0, s1, n, exact, s0.saturating_add_signed(grown)));
            grown += n as isize - (s1 - s0) as isize;
        }
        for &(s0, s1, n, exact, new_at) in placed.iter().rev() {
            let p0 = self.lines.pos(s0 as u32).to_point();
            let new_end_position = point_after(p0, &text[new_at..new_at + n]);
            let edit = if exact {
                InputEdit {
                    start_byte: s0,
                    old_end_byte: s1,
                    new_end_byte: s0 + n,
                    start_position: p0,
                    old_end_position: self.lines.pos(s1 as u32).to_point(),
                    new_end_position,
                }
            } else {
                // Start late enough to touch few nodes, early enough that the old bytes it
                // replaces cover a net removal and that it starts no later than its new end.
                let d = n as isize - (s1 - s0) as isize;
                let by_rows = self
                    .lines
                    .line_start(new_end_position.row as u32)
                    .map_or(s1, |b| b as usize);
                let mut x = (s1 - (-d).max(0) as usize).min(by_rows).max(s0);
                while !self.text.is_char_boundary(x) {
                    x -= 1;
                }
                InputEdit {
                    start_byte: x,
                    old_end_byte: s1,
                    new_end_byte: (s1 as isize + d) as usize,
                    start_position: self.lines.pos(x as u32).to_point(),
                    old_end_position: self.lines.pos(s1 as u32).to_point(),
                    new_end_position,
                }
            };
            self.tree.edit(&edit);
        }
        self.text = text;
        self.lines.rebuild(&self.text);
        self.version += 1;
        self.dirty = None;
        self.stale = true;
        self.pending = Some(Pending {
            version: self.version,
            since: Vec::new(),
        });
        Reparse {
            text: self.text.clone(),
            tree: before_tree,
            edits: fine,
            retired: ext_tree,
            version: self.version,
            id: self.id,
        }
    }

    /// Whether a detached reparse is in flight (the tree is interpolated, not a parse).
    pub fn is_interpolated(&self) -> bool {
        self.pending.is_some()
    }

    /// Installs a finished [`Reparse`]: its tree and symbols if nothing changed since; with
    /// the edits made meanwhile replayed on its tree and reparsed incrementally here
    /// otherwise. A reparse older than the newest one, or of a replaced text, is dropped.
    pub fn install(&mut self, r: Reparsed) -> (Installed, Retired) {
        let current = matches!(&self.pending, Some(p) if p.version == r.version);
        if r.id != self.id || !current {
            let retired = Retired {
                _tree: None,
                _symbols: None,
                _reparse: Some(r),
            };
            return (Installed::Stale, retired);
        }
        let Some(p) = self.pending.take() else {
            unreachable!("checked above");
        };
        self.version += 1;
        let Reparsed {
            tree: new_tree,
            symbols,
            text,
            ..
        } = r;
        drop(text);
        let old_symbols = std::mem::replace(&mut self.symbols, symbols);
        self.ext_lines = self.lines.line_count() as u32;
        if p.since.is_empty() {
            let old_tree = std::mem::replace(&mut self.tree, new_tree);
            let retired = Retired {
                _tree: Some(old_tree),
                _symbols: Some(old_symbols),
                _reparse: None,
            };
            self.ext_tree = None;
            self.dirty = None;
            self.stale = false;
            return (Installed::Current, retired);
        }
        // The new symbols are those of the reparsed text: the edits since are their dirty
        // region, and the reparsed tree moved with them is their `ext_tree` (ADR 0201; the
        // reparse below keeps it there).
        let mut tree = new_tree;
        let mut dirty = None;
        for e in &p.since {
            tree.edit(e);
            dirty = Some(Dirty::add(
                dirty,
                e.start_byte as u32,
                e.old_end_byte as u32,
                (e.new_end_byte - e.start_byte) as u32,
            ));
        }
        self.ext_lines = self.ext_lines_before(&p.since);
        let old_tree = std::mem::replace(&mut self.tree, tree);
        self.ext_tree = None;
        self.dirty = dirty;
        self.reparse_tree();
        self.stale = true;
        let retired = Retired {
            _tree: Some(old_tree),
            _symbols: Some(old_symbols),
            _reparse: None,
        };
        (Installed::Replayed, retired)
    }

    /// Line count of the text before `since` (the edits made after a reparse's text).
    fn ext_lines_before(&self, since: &[InputEdit]) -> u32 {
        let mut lines = self.lines.line_count() as i64;
        for e in since {
            lines -= e.new_end_position.row as i64 - e.old_end_position.row as i64;
        }
        lines.max(1) as u32
    }

    /// Reparses only; symbols are updated by [`ParsedFile::reparse`]. While a detached
    /// reparse is in flight nothing is parsed here (the tree stays interpolated; `install`
    /// replays the edits).
    fn reparse_tree(&mut self) {
        if self.pending.is_some() {
            self.stale = true;
            return;
        }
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
        if self.pending.is_none() {
            self.update_symbols();
        }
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
