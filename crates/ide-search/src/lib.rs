//! Quick-open fuzzy matching and project text search.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.
//!
//! First slice (A-04 demo): [`FuzzyMatcher`], a subsequence matcher in the style of fzf's v1
//! algorithm: O(n) per candidate, no allocation per candidate, results written into a reused
//! buffer. B-04 owns the measured version (`search.quickopen` budget).

mod fuzzy;

pub use fuzzy::{FuzzyMatcher, Match};
