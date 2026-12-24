//! Structural index (ST-01): tree-sitter parsing and symbol tables.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework. Every fact
//! produced here is *syntactic* ([`Origin::Syntactic`]).
//!
//! - [`ParsedFile`]: an open document kept parsed under edits; [`ParsedFile::symbols`] and
//!   [`ParsedFile::outline`] give its modules, functions, clauses, tests and more.
//! - [`Highlighter`]: highlight spans for a visible byte range.
//! - [`SymbolTable`]: workspace-wide `Module.function/arity` lookup and the quick-open
//!   candidate list, with names interned in a string arena.
//! - [`index_workspace`]: cold index of a project directory, dependencies included.
//! - [`index_workspace_cached`]: the same, with dependencies reused from an on-disk cache
//!   keyed by `mix.lock` entries ([`DepCache`], ticket P-01).
//!
//! See `crates/ide-index/README.md` for usage examples.

mod depcache;
mod dump;
mod editing;
mod extract;
mod feed;
pub mod framework;
mod grammar;
mod highlight;
mod intern;
mod parsed;
mod reextract;
mod scan;
mod span;
mod table;
#[doc(hidden)]
pub mod testgen;
mod workspace;

pub use depcache::{CachedIndex, DepCache, DepCacheStats, FACTS_REVISION, index_workspace_cached};
pub use dump::dump;
pub use editing::{
    CommentStyle, DoBlock, Enclosing, Fold, TextContext, comment_style_at, toggle_comments,
    toggle_line_comments,
};
pub use extract::{
    AttrKind, AttributeDecl, Clause, DefKind, DepElement, DepsDecl, Extractor, FileSymbols,
    FunctionDef, HeexRegion, ModuleDef, ModuleKind, NONE, Origin, TestBlock, TestKind, Visibility,
};
pub use highlight::{
    HEEX_MAX_BYTES, HighlightKind, HighlightSpan, Highlighter, prepare_highlighting,
};
pub use intern::{Interner, NameId};
pub use parsed::{
    Installed, OutlineItem, OutlineKind, ParsedFile, Reparse, Reparsed, Retired, TextEdit,
    outline_into,
};
pub use scan::{ExUnitDecl, ExUnitDeclKind, Scanner};
pub use span::{LineIndex, Pos, Span};
pub use table::{Candidate, CandidateKind, FileId, FileInfo, SymbolTable};
pub use workspace::{
    FILES_PER_WORKER, FileIndexer, IndexEngine, IndexOptions, IndexStats, SKIP_DIRS,
    WorkspaceIndex, deps_in_use, index_workspace, list_sources,
};

/// The tree-sitter Elixir language, for callers that need raw trees (tests, tools).
///
/// This is tree-sitter-elixir with `end` lexed as a reserved word (ADR 0200).
pub fn elixir_language() -> tree_sitter::Language {
    grammar::Grammar::get().elixir.clone()
}

/// Whether [`elixir_language`] carries the reserved-`end` lexer patch (ADR 0200); false
/// only if the bundled grammar's layout changed, which a test catches.
pub fn elixir_language_is_patched() -> bool {
    grammar::Grammar::get().patched
}
