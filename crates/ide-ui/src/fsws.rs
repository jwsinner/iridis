//! The open folder's `ide_fs::FsWorkspace` (B-03): walk, watch and refresh on its own
//! thread, publishing tree snapshots and change batches; the UI thread is woken through an
//! async channel and drains the events (ADR 0193).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ide_fs::WalkOptions;
use ide_fs::service::{FsWorkspace, WorkspaceEvent};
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

/// Opens `root`: everything is listed (`deps/`, `_build/` and ignored folders as lazy,
/// flagged entries; ignored files flagged), and watched.
pub fn open(root: &Path) -> FsHandle {
    let (tx, wake) = async_channel::bounded(1);
    let opened = Instant::now();
    let ws = FsWorkspace::open(
        root,
        WalkOptions::default(),
        WatchConfig::default(),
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
