//! Readable output (ticket O-01): errors, crash reports and logs without the flood.
//!
//! The console of a run, a Mix job's output, a test's captured log and pasted text are
//! recognised into **entries** ([`Entry`]) one line at a time ([`Output::push_line`]), off
//! the UI thread. The raw text is always kept: entries partition the lines, and the
//! readable view draws structure over the text, never in place of it.
//!
//! - [`clean`]: bytes to the console's clean lines.
//! - [`line`]: what one line looks like (Logger headers, compiler and ExUnit output).
//! - [`frames`]: stack frames, classified with D-03's rules and folded.
//! - [`term`]: `inspect` text as the inspector's [`TermView`](ide_runtime::helper::inspect::TermView).
//! - [`mask`]: secrets masked in what a card, a tree or a copy shows.
//! - [`model`]: [`Output`], the recogniser and the grouping (requests, crash cards, compile
//!   cascades, repeats, "since last save").
//! - [`rows`]: the visible rows for a filter and an expansion state.
//! - [`handler`]: records of the helper's Logger handler (instrumented runs).
//!
//! Decisions: ADRs 0790–0809.

pub mod clean;
pub mod display;
pub mod entry;
pub mod frames;
pub mod handler;
pub mod line;
pub mod mask;
pub mod model;
pub mod rows;
pub mod term;

pub use entry::{Entry, EntryId, Kind, Level, Source};
pub use model::Output;
pub use rows::{Filter, Row, RowKind, Rows};
