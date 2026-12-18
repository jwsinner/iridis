//! Read-only git integration: repository discovery, status, gutter change markers and
//! diffs (spec VC-01, ticket C-09).
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.

pub mod diff;
mod lines;
pub mod markers;
mod myers;
mod repo;
pub mod service;
pub mod statcache;
pub mod status;
mod untracked;

pub use diff::{DiffOptions, FileDiff, NewSide, diff_file};
pub use markers::{BaseLines, ByteChange, Hunk, LineMarkers, Marker, MarkerKind};
pub use repo::{
    Base, BaseRead, BaseSide, Discovery, GitError, MAX_BASE_BYTES, ObjectId, OpenOptions, Repo,
    RepoInfo, RepoKind,
};
pub use service::{GitService, GitUpdate, ServiceConfig};
pub use status::{
    Change, Conflict, Counts, Entry, EntryKind, FileState, Head, Operation, Refresh, Status,
    StatusEngine, StatusOptions, Submodules, Untracked, Upstream,
};
