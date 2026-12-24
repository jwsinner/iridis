//! Workspace walk, ignore rules, watchers and conflict detection.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.
//!
//! - [`walk`] lists a project as a flat pre-order arena with stable [`EntryId`]s that a
//!   virtualized tree renders without building a node graph; ignore rules follow git
//!   ([`ignore`], matching by `gix-ignore`); `deps/` and `_build/` are listed, flagged and
//!   walked on request.
//!   [`ProjectTree::refresh`] re-reads only dirty directories.
//! - [`ops`]: create, rename, move; [`delete`]: delete to the system trash, restore, and
//!   permanent delete after the user said so (the only module that removes anything).
//! - [`watch`]: OS file watchers with debounce and bounded storm handling.
//! - [`docs`]: what to do with open documents when their files change on disk.
//! - [`snapshot`]: trees saved on close and validated on the next open (P-03).
//! - [`session`]: the session file (open documents, active document, opaque UI state).
//! - [`service`]: all of the above on one background thread, publishing tree snapshots.
//! - [`read_text`] / [`write_text_checked`]: the demo's conflict-checked text I/O (ADR 0034),
//!   kept until the GUI moves to `ide-doc` (B-02).
//!
//! Decisions: ADR 0140–0145. Speed of light: `docs/perf/b-03-walk.md`.

pub mod delete;
pub mod docs;
pub mod ignore;
pub mod ops;
pub mod service;
pub mod session;
pub mod snapshot;
mod stamp;
mod sys;
mod tree;
pub mod unseen;
mod walk;
pub mod watch;

pub use stamp::{FileStamp, ReadText, WriteError, current_stamp, read_text, write_text_checked};
pub use tree::{DirStamp, RACY_NS};
pub use walk::{
    DEFAULT_LAZY_DIRS, DEFAULT_SKIP_DIRS, DirtyDir, Entry, EntryFlags, EntryId, NO_PARENT,
    ProjectTree, Refresh, TreeDelta, WalkOptions, walk, walk_with_rules,
};

#[cfg(test)]
mod testutil {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Minimal temp dir (no external crate), removed on drop.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let mut name = String::from("ide-fs-test-");
            name.push_str(&std::process::id().to_string());
            name.push('-');
            name.push_str(&N.fetch_add(1, Ordering::Relaxed).to_string());
            let p = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
