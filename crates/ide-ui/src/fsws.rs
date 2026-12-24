//! The open folder's `ide_fs::FsWorkspace` (B-03): walk, watch and refresh on its own
//! thread, publishing tree snapshots and change batches; the UI thread is woken through an
//! async channel and drains the events (ADR 0193).
//!
//! Folders open with [`Persist`] (P-06, ADR 0350): the first tree is the one the last
//! session saved, validated by re-stat (ADR 0301), and the tree is saved again when the
//! workspace is dropped (folder switch, window close, quit).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ide_fs::WalkOptions;
use ide_fs::service::{FsWorkspace, Persist, WorkspaceEvent};
use ide_fs::snapshot::{Restat, TreeCache};
use ide_fs::watch::WatchConfig;

use crate::prefetch::Walked;

/// A workspace and the channel its thread wakes the UI through (bounded to one pending
/// wake: wakes coalesce, the UI drains every queued event per wake).
pub struct FsHandle {
    /// The workspace (dropping it stops and joins its thread: drop it off the UI thread).
    pub ws: FsWorkspace,
    /// One message per batch of queued events.
    pub wake: async_channel::Receiver<()>,
    /// When it was opened (for the walk duration of the first tree).
    pub opened: Instant,
    /// The folder.
    pub root: std::path::PathBuf,
}

/// Where saved project trees live: the user cache directory (`ide-fs`'s default), or
/// `<IRIDIS_DATA_DIR>/cache/tree` when that override isolates a profile, so a perf run's
/// cold state is cold and its warm state stays inside its data directory.
pub fn tree_cache_dir() -> Option<std::path::PathBuf> {
    if std::env::var_os(crate::paths::ENV_DATA_DIR).is_some_and(|v| !v.is_empty()) {
        crate::paths::cache_dir().map(|d| d.join("tree"))
    } else {
        TreeCache::default_dir()
    }
}

/// Opens `root`: everything is listed (`deps/`, `_build/` and ignored folders as lazy,
/// flagged entries; ignored files flagged), and watched. Starts from the saved tree when
/// one validates.
pub fn open(root: &Path) -> FsHandle {
    let (tx, wake) = async_channel::bounded(1);
    let opened = Instant::now();
    let persist = Persist {
        cache: TreeCache::new(tree_cache_dir()),
        source: Box::new(Restat),
    };
    let home = std::env::home_dir();
    let ws = FsWorkspace::open_with(
        root,
        walk_options(root, home.as_deref()),
        WatchConfig::default(),
        Some(persist),
        move || {
            let _ = tx.try_send(());
        },
    );
    FsHandle {
        ws,
        wake,
        opened,
        root: root.to_owned(),
    }
}

/// Waits (blocking) for the first tree. Other events before it are returned to be handled
/// by the UI. `Err` when the walk failed or took longer than `timeout`.
pub fn first_tree(h: &FsHandle, timeout: Duration) -> (Walked, Vec<WorkspaceEvent>) {
    let mut early = Vec::new();
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match h.ws.recv_timeout(left) {
            Some(WorkspaceEvent::Tree(t)) => {
                let ms = h.opened.elapsed().as_secs_f64() * 1000.0;
                log::info!("first tree: {:?} in {ms:.2} ms", h.ws.outcome());
                return ((Ok::<Arc<_>, String>(t), ms), early);
            }
            Some(ev) => early.push(ev),
            None => {
                let why = early
                    .iter()
                    .find_map(|e| match e {
                        WorkspaceEvent::Warning(w) => Some(w.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| "the folder could not be read in time".to_owned());
                return ((Err(why), 0.0), early);
            }
        }
    }
}

/// Folders of a home directory that start unloaded when the home directory itself (or a
/// folder above it) is opened (ZED-23, ADR 1150): caches and toolchains that hold most of
/// its files, and on macOS the folders whose reading asks for the user's permission
/// (Desktop, Documents, Downloads, the photo and music libraries, other apps' data). They
/// are listed, and load when expanded.
pub const HOME_LAZY_DIRS: &[&str] = &[
    "Library",
    "Desktop",
    "Documents",
    "Downloads",
    "Pictures",
    "Movies",
    "Music",
    "Applications",
    "Public",
    ".cache",
    ".local",
    ".cargo",
    ".rustup",
    ".npm",
    ".asdf",
    ".mix",
    ".hex",
    "snap",
    "go",
    "AppData",
];

/// The walk for `root`: the defaults, plus [`HOME_LAZY_DIRS`] when `root` is the home
/// directory or contains it.
pub fn walk_options(root: &Path, home: Option<&Path>) -> WalkOptions {
    let mut o = WalkOptions::default();
    if home.is_some_and(|h| h.starts_with(root)) {
        o.lazy_dirs
            .extend(HOME_LAZY_DIRS.iter().map(|d| (*d).to_owned()));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::walk_options;
    use std::path::Path;

    /// Opening `~` walked everything under it on main: on macOS that read Documents,
    /// Pictures and `~/Library`, so the system asked for permission once per folder, and
    /// everywhere the caches filled the 250,000-entry budget.
    #[test]
    fn a_home_folder_starts_with_its_big_and_private_folders_unloaded() {
        let home = Path::new("/home/someone");
        for root in ["/home/someone", "/home", "/"] {
            let o = walk_options(Path::new(root), Some(home));
            for d in ["Library", "Documents", ".cache", "node_modules"] {
                assert!(o.lazy_dirs.iter().any(|l| l == d), "{root}: {d}");
            }
        }
        let o = walk_options(Path::new("/home/someone/code/app"), Some(home));
        assert!(!o.lazy_dirs.iter().any(|l| l == "Documents"));
        assert_eq!(o.lazy_dirs, ide_fs::WalkOptions::default().lazy_dirs);
    }
}
