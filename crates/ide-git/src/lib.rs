//! Read-only git integration: repository discovery, status, gutter change markers and
//! diffs (spec VC-01, ticket C-09).
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.

mod lines;
pub mod markers;
mod myers;
