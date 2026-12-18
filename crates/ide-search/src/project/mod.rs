//! Project search and replace (ticket B-05).
//!
//! [`SearchQuery`] → [`CompiledQuery`] → [`ProjectSearch`] over the caller's file list with
//! a [`PathFilter`] and dirty-buffer [`Overlay`]s; results stream as [`SearchBatch`]es.
//! Replace: [`ReplacePlan`] from the files with hits, preview, then apply per file. Design
//! and measurements: ADRs 0161–0162, docs/perf/b-05-search.md.

mod engine;
mod filter;
mod query;
mod replace;

pub use engine::{
    CancelToken, FileHits, LineHit, Overlay, ProjectSearch, SearchBatch, SearchOptions,
    SearchSummary, Source, Span, search_text,
};
pub use filter::{GlobError, PathFilter};
pub use query::{Case, CompiledQuery, QueryError, SearchCache, SearchQuery};
pub use replace::{
    Conflict, ConflictReason, FilePlan, PlannedEdit, Preview, PreviewLine, ReplacePlan,
    ReplaceTarget,
};
