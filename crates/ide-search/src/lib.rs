//! Quick-open fuzzy matching and project text search.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework; a hot crate
//! (§3.4). Two halves:
//!
//! - **Quick-open and the command palette** (B-04, [`quick`]): [`Candidates`] (paths and
//!   interned symbol labels stored once as flat arrays), [`QuickOpen`] (per-keystroke query
//!   with incremental narrowing and top-k, allocation-free after warm-up) and
//!   [`CommandPalette`] (titles plus aliases). ADR 0160.
//! - **Project search and replace** (B-05, [`project`]): [`ProjectSearch`] over a caller's
//!   file list (literal/regex, case options, whole word, include/exclude, dirty buffers from
//!   ide-doc, streaming with a cap and cancellation) and [`ReplacePlan`] (full preview,
//!   per-file edits, conflicts when the file changed since the search). ADRs 0161–0162.
//!
//! [`FuzzyMatcher`] is the A-04 demo slice (fzf-v1 style, scores candidates from an
//! iterator); kept for its callers, superseded by [`QuickOpen`] (see the README).

mod fuzzy;
pub mod project;
pub mod quick;

pub use fuzzy::{FuzzyMatcher, Match};
pub use project::{
    CancelToken, Case, CompiledQuery, Conflict, ConflictReason, FileHits, FilePlan, GlobError,
    LineHit, Overlay, PathFilter, PlannedEdit, Preview, PreviewLine, ProjectSearch, QueryError,
    ReplacePlan, ReplaceTarget, SearchBatch, SearchCache, SearchOptions, SearchQuery,
    SearchSummary, Source, Span, search_text,
};
pub use quick::{
    CandidateKind, Candidates, CommandPalette, MAX_CANDIDATES, PaletteMatch, QuickOpen,
};
