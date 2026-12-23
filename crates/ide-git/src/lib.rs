//! Git integration: repository discovery, status, gutter change markers and diffs read
//! in-process (spec VC-01, ticket C-09), and the user's explicit commands (stage, commit,
//! blame, branches, fetch/pull/push) run through the installed `git` (spec §8.9, ticket
//! C-09b).
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.

pub mod blame;
pub mod cli;
pub mod commit;
pub mod diff;
pub mod guard;
mod lines;
pub mod markers;
mod myers;
mod repo;
pub mod service;
pub mod statcache;
pub mod status;
mod untracked;
pub mod refs;
pub mod write;

pub use diff::{DiffOptions, FileDiff, NewSide, diff_file};
pub use markers::{BaseLines, ByteChange, Hunk, LineMarkers, Marker, MarkerKind};
pub use blame::{Blame, BlameCommit, BlameLine};
pub use cli::{Cancel, Git, GitCli, RunOptions};
pub use commit::{CommitRequest, Committed};
pub use refs::{Branch, CommitDetail, LogEntry, RemoteOp};
pub use write::LineSelection;
pub use repo::{
    Base, BaseRead, BaseSide, Discovery, ErrorKind, GitError, MAX_BASE_BYTES, ObjectId, OpenOptions, Repo,
    RepoInfo, RepoKind,
};
pub use service::{GitService, GitUpdate, ServiceConfig};
pub use status::{
    Change, Conflict, Counts, Entry, EntryKind, FileState, Head, Operation, Refresh, Status,
    StatusEngine, StatusOptions, Submodules, Untracked, Upstream,
};
