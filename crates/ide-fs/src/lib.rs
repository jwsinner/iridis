//! Workspace walk, ignore rules, watchers and conflict detection.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.
//!
//! First slice (A-04 demo): [`walk`] lists a project as a flat pre-order arena that a
//! virtualized tree can render without building a node graph, and [`read_text`] /
//! [`write_text_checked`] guarantee a save never silently overwrites a file that changed on
//! disk since it was read. Ignore files, watchers and recovery arrive with B-03 and B-06.

mod stamp;
mod walk;

pub use stamp::{FileStamp, ReadText, WriteError, current_stamp, read_text, write_text_checked};
pub use walk::{DEFAULT_SKIP_DIRS, Entry, NO_PARENT, ProjectTree, WalkOptions, walk};

#[cfg(test)]
mod testutil {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Minimal temp dir (no external crate), removed on drop.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "ide-fs-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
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
