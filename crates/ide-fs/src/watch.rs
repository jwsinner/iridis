//! OS file watchers with debounce and bounded storm handling (ADR 0142, 0143).
//!
//! ```text
//! OS (inotify / FSEvents / ReadDirectoryChangesW)
//!   → notify's thread: converts each event, try_send into a bounded queue (never blocks;
//!     a full queue sets an overflow flag = "rescan the root")
//!   → debounce thread: coalesces per path; after `max_paths` distinct paths it stops
//!     tracking paths and collects their directories ("rescan subtree"), after `max_dirs`
//!     directories it collapses to the root; flushes when quiet for `debounce`, at the latest
//!     `max_delay` after the first event
//!   → sink(FsBatch)
//! ```
//!
//! Invariants: memory is bounded by `queue + max_paths + max_dirs` paths whatever the event
//! rate; the sink is called from the debounce thread only, at most once per `debounce`
//! interval while events keep coming (at least every `max_delay`); no event is lost without
//! a `rescan` covering its path.
//!
//! Watch strategy: on Linux one non-recursive inotify watch per walked directory
//! ([`FsWatcher::sync_dirs`]), so `_build`, `deps`, `.git` and ignored directories cost no
//! watches; on macOS and Windows one recursive watch on the root (FSEvents and
//! ReadDirectoryChangesW are recursive natively and cheap), with events under unloaded
//! directories dropped by a prefix filter ([`FsWatcher::set_filter`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode, ModifyKind, RenameMode};
use notify::{Event, EventKind, PathOp, RecursiveMode, WatchPathConfig, Watcher};

use crate::walk::{ProjectTree, TreeDelta};

/// Debounce and storm limits.
#[derive(Clone, Debug)]
pub struct WatchConfig {
    /// Flush after this long without new events.
    pub debounce: Duration,
    /// Flush at the latest this long after the first event of a batch.
    pub max_delay: Duration,
    /// Distinct paths tracked per batch before collapsing into directory rescans.
    pub max_paths: usize,
    /// Directories collected for rescan before collapsing to a root rescan.
    pub max_dirs: usize,
    /// Capacity of the queue between the OS watcher thread and the debounce thread.
    pub queue: usize,
    /// Refuse directory watches beyond this many, as the OS limit would (tests and
    /// diagnostics: the real limit is per user and system-wide). `None`: only the OS's.
    pub watch_cap: Option<usize>,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(50),
            max_delay: Duration::from_millis(300),
            max_paths: 2048,
            max_dirs: 256,
            queue: 16 * 1024,
            watch_cap: None,
        }
    }
}

/// One change, after coalescing. The kind reflects the final state on disk when the batch
/// was flushed: a file created and deleted within one batch is not reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsChange {
    /// The path did not exist before this batch and does now (also reported for a file
    /// replaced by an atomic save, whose old inode went away).
    Created(PathBuf),
    /// The path existed and its content or metadata changed.
    Modified(PathBuf),
    /// The path no longer exists.
    Removed(PathBuf),
    /// Renamed within the watched tree (where the OS pairs the two names).
    Renamed {
        /// Old path (gone).
        from: PathBuf,
        /// New path (exists).
        to: PathBuf,
    },
}

impl FsChange {
    /// Every path the change touches.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        let (a, b) = match self {
            FsChange::Created(p) | FsChange::Modified(p) | FsChange::Removed(p) => {
                (p.as_path(), None)
            }
            FsChange::Renamed { from, to } => (from.as_path(), Some(to.as_path())),
        };
        std::iter::once(a).chain(b)
    }
}

/// A debounced batch of changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FsBatch {
    /// Individual changes, sorted by path.
    pub changes: Vec<FsChange>,
    /// Subtrees whose individual changes were coalesced (storm) or lost (OS queue
    /// overflow): everything under them may have changed. Sorted, none inside another.
    pub rescan: Vec<PathBuf>,
}

impl FsBatch {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.rescan.is_empty()
    }

    /// Whether `path` is touched by this batch (a change of it, or under a rescanned subtree).
    pub fn touches(&self, path: &Path) -> bool {
        self.rescan.iter().any(|r| path.starts_with(r))
            || self.changes.iter().any(|c| c.paths().any(|p| p == path))
    }
}

/// Counters for tests and diagnostics.
#[derive(Debug, Default)]
pub struct WatchStats {
    /// OS events received.
    pub events: AtomicU64,
    /// Events dropped because the queue was full (each overflow becomes a root rescan).
    pub dropped: AtomicU64,
    /// Batches delivered.
    pub batches: AtomicU64,
    /// Times a batch collapsed into directory rescans.
    pub storms: AtomicU64,
    /// Largest number of distinct paths held at once.
    pub peak_paths: AtomicU64,
}

/// How directories are watched on this OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchMode {
    /// One non-recursive watch per walked directory (Linux inotify).
    PerDirectory,
    /// One recursive watch on the root (macOS FSEvents, Windows ReadDirectoryChangesW).
    Recursive,
}

/// The mode used on this OS.
pub const WATCH_MODE: WatchMode = if cfg!(any(target_os = "linux", target_os = "android")) {
    WatchMode::PerDirectory
} else {
    WatchMode::Recursive
};

/// Which OS limit stopped the watcher: changes in some folders are then not reported, and
/// the tree is checked again when the window regains focus instead (VSC-12, ADR 1150).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchLimit {
    /// The number of watches per user (Linux `fs.inotify.max_user_watches`).
    Watches,
    /// The number of watchers per user (Linux `fs.inotify.max_user_instances`).
    Instances,
    /// The process's open-file limit (`ulimit -n`; Windows and macOS hold a handle or
    /// stream per watcher too).
    OpenFiles,
}

impl std::fmt::Display for WatchLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            WatchLimit::Watches => "OS file watch limit reached (fs.inotify.max_user_watches)",
            WatchLimit::Instances => {
                "OS file watcher limit reached (fs.inotify.max_user_instances)"
            }
            WatchLimit::OpenFiles => "too many open files to watch the folder",
        })
    }
}

impl std::error::Error for WatchLimit {}

impl WatchLimit {
    /// The limit an I/O error from the watcher stands for, if it is one.
    pub fn of(e: &io::Error) -> Option<WatchLimit> {
        if let Some(l) = e.get_ref().and_then(|x| x.downcast_ref::<WatchLimit>()) {
            return Some(*l);
        }
        match e.raw_os_error() {
            // ENOSPC from inotify_add_watch.
            Some(28) if cfg!(any(target_os = "linux", target_os = "android")) => {
                Some(WatchLimit::Watches)
            }
            // EMFILE from inotify_init1 is the per-user instance limit or this process's
            // descriptors: if a file still opens, it was the former.
            Some(24) if cfg!(any(target_os = "linux", target_os = "android")) => {
                Some(match std::fs::File::open("/dev/null") {
                    Ok(_) => WatchLimit::Instances,
                    Err(_) => WatchLimit::OpenFiles,
                })
            }
            Some(23 | 24) if cfg!(unix) => Some(WatchLimit::OpenFiles),
            // ERROR_TOO_MANY_OPEN_FILES.
            Some(4) if cfg!(windows) => Some(WatchLimit::OpenFiles),
            _ => None,
        }
    }
}

enum Raw {
    Event(Event),
    Filter(Filter),
    /// Look at the stop and overflow flags now (sent by `Drop` and after an overflow, so
    /// an idle debounce thread blocks without a timeout instead of polling).
    Wake,
}

/// Paths whose events are dropped before coalescing (unloaded subtrees), except exact
/// paths that are kept (open documents inside them).
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Sorted directory prefixes to drop.
    pub drop_under: Vec<PathBuf>,
    /// Sorted exact paths kept even under a dropped prefix.
    pub keep: Vec<PathBuf>,
}

impl Filter {
    fn drops(&self, p: &Path) -> bool {
        if self.drop_under.is_empty() || self.keep.binary_search_by(|k| k.as_path().cmp(p)).is_ok()
        {
            return false;
        }
        p.ancestors().any(|a| {
            self.drop_under
                .binary_search_by(|d| d.as_path().cmp(a))
                .is_ok()
        })
    }

    /// The filter for a tree: drop events under every unloaded or skipped directory.
    pub fn for_tree(tree: &ProjectTree, keep: &[PathBuf]) -> Filter {
        use crate::walk::EntryFlags;
        let mut drop_under: Vec<PathBuf> = tree
            .iter()
            .filter(|(_, e)| e.is_dir && e.flags.contains(EntryFlags::UNLOADED))
            .map(|(i, _)| tree.path(i))
            .chain(tree.options().skip_dirs.iter().map(|s| tree.root().join(s)))
            .collect();
        drop_under.sort();
        let mut keep = keep.to_vec();
        keep.sort();
        Filter { drop_under, keep }
    }
}

/// An OS file watcher for one project root, delivering debounced [`FsBatch`]es to a sink.
pub struct FsWatcher {
    watcher: notify::RecommendedWatcher,
    root: PathBuf,
    watched: BTreeSet<PathBuf>,
    tx: SyncSender<Raw>,
    stats: Arc<WatchStats>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    watch_cap: Option<usize>,
}

impl FsWatcher {
    /// Starts watching `root`. On [`WatchMode::Recursive`] systems the whole tree is
    /// watched at once; on [`WatchMode::PerDirectory`] only the root until
    /// [`sync_dirs`](Self::sync_dirs) adds the walked directories.
    pub fn new(
        root: &Path,
        config: WatchConfig,
        sink: impl FnMut(FsBatch) + Send + 'static,
    ) -> io::Result<FsWatcher> {
        let (tx, rx) = sync_channel::<Raw>(config.queue.max(16));
        let watch_cap = config.watch_cap;
        let stats = Arc::new(WatchStats::default());
        let overflow = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let handler_tx = tx.clone();
        let handler_stats = stats.clone();
        let handler_overflow = overflow.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            handler_stats.events.fetch_add(1, Ordering::Relaxed);
            let ev = match res {
                Ok(ev) => ev,
                // A watcher error: be safe and rescan.
                Err(_) => Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan),
            };
            match handler_tx.try_send(Raw::Event(ev)) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    handler_stats.dropped.fetch_add(1, Ordering::Relaxed);
                    handler_overflow.store(true, Ordering::Release);
                    // After the store: if this fails too, the queue still holds events the
                    // debounce thread receives after it, and it checks the flag then.
                    let _ = handler_tx.try_send(Raw::Wake);
                }
                Err(TrySendError::Disconnected(_)) => {}
            }
        })
        .map_err(to_io)?;
        let thread_stats = stats.clone();
        let thread_stop = stop.clone();
        let thread_root = root.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("ide-fs-watch".into())
            .spawn(move || {
                debounce_loop(
                    rx,
                    config,
                    thread_root,
                    overflow,
                    thread_stop,
                    thread_stats,
                    sink,
                )
            })?;
        let mut w = FsWatcher {
            watcher,
            root: root.to_path_buf(),
            watched: BTreeSet::new(),
            tx,
            stats,
            stop,
            thread: Some(thread),
            watch_cap,
        };
        let mode = match WATCH_MODE {
            WatchMode::PerDirectory => RecursiveMode::NonRecursive,
            WatchMode::Recursive => RecursiveMode::Recursive,
        };
        w.watcher.watch(root, mode).map_err(to_io)?;
        w.watched.insert(root.to_path_buf());
        Ok(w)
    }

    /// The watched root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Event counters.
    pub fn stats(&self) -> &WatchStats {
        &self.stats
    }

    /// Makes the watched directories match the tree's walked directories (Linux; a no-op
    /// on recursive systems). Returns the directories newly watched: the caller refreshes
    /// them once more, because files created between their walk and their watch were not
    /// seen. An error (e.g. the inotify watch limit) leaves the directories before the
    /// failure watched.
    pub fn sync_dirs(&mut self, tree: &ProjectTree) -> io::Result<Vec<PathBuf>> {
        if WATCH_MODE == WatchMode::Recursive {
            return Ok(Vec::new());
        }
        let mut want: Vec<PathBuf> = tree.loaded_dirs().collect();
        want.sort();
        want.dedup();
        let mut ops = Vec::new();
        let mut added = Vec::new();
        {
            let mut have = self.watched.iter().peekable();
            let mut want_it = want.iter().peekable();
            loop {
                match (want_it.peek(), have.peek()) {
                    (Some(w), Some(h)) if w == h => {
                        want_it.next();
                        have.next();
                    }
                    (Some(w), h) if h.is_none_or(|h| w < h) => {
                        ops.push(PathOp::Watch(
                            (*w).clone(),
                            WatchPathConfig::new(RecursiveMode::NonRecursive),
                        ));
                        added.push((*w).clone());
                        want_it.next();
                    }
                    (_, Some(h)) => {
                        // Gone or unloaded. A deleted directory's watch is already gone.
                        if h.exists() {
                            ops.push(PathOp::Unwatch((*h).clone()));
                        }
                        have.next();
                    }
                    (None, None) => break,
                    (Some(_), None) => unreachable!(),
                }
            }
        }
        self.watched = want.into_iter().collect();
        self.run_ops(ops, added)
    }

    /// [`sync_dirs`](Self::sync_dirs) for a tree refreshed from the one last synced, from
    /// its [`ProjectTree::delta`] alone: cost proportional to the directories that changed,
    /// not to the tree. Same result and error behaviour.
    pub fn apply_delta(&mut self, delta: &TreeDelta) -> io::Result<Vec<PathBuf>> {
        if WATCH_MODE == WatchMode::Recursive {
            return Ok(Vec::new());
        }
        let mut ops = Vec::new();
        let mut added = Vec::new();
        for r in &delta.removed_dirs {
            if self.watched.remove(r) && r.exists() {
                ops.push(PathOp::Unwatch(r.clone()));
            }
        }
        for a in &delta.added_dirs {
            if self.watched.insert(a.clone()) {
                ops.push(PathOp::Watch(
                    a.clone(),
                    WatchPathConfig::new(RecursiveMode::NonRecursive),
                ));
                added.push(a.clone());
            }
        }
        self.run_ops(ops, added)
    }

    fn run_ops(
        &mut self,
        mut ops: Vec<PathOp>,
        mut added: Vec<PathBuf>,
    ) -> io::Result<Vec<PathBuf>> {
        // The test cap stands in for the OS limit: the watches past it fail the way
        // inotify's ENOSPC does, after the ones before it were added.
        let mut capped = false;
        if let Some(cap) = self.watch_cap {
            let mut over = self.watched.len().saturating_sub(cap);
            while over > 0 {
                let Some(i) = ops.iter().rposition(|o| matches!(o, PathOp::Watch(..))) else {
                    break;
                };
                if let PathOp::Watch(p, _) = ops.remove(i) {
                    self.watched.remove(&p);
                    added.retain(|a| *a != p);
                }
                over -= 1;
                capped = true;
            }
        }
        let result = if ops.is_empty() {
            Ok(())
        } else {
            self.watcher.update_paths(ops)
        };
        match result {
            Ok(()) if capped => Err(io::Error::other(WatchLimit::Watches)),
            Ok(()) => Ok(added),
            Err(e) => {
                // Watches not added are not watched (unwatches not done stay watched,
                // which only costs events that are filtered later).
                for op in &e.remaining {
                    if let PathOp::Watch(p, _) = op {
                        self.watched.remove(p);
                    }
                }
                Err(to_io(e.source))
            }
        }
    }

    /// Replaces the event filter (events under unloaded directories are dropped before
    /// they count towards storm limits).
    pub fn set_filter(&self, filter: Filter) {
        let _ = self.tx.send(Raw::Filter(filter));
    }

    /// Watches one extra file (an open document outside the walked directories).
    pub fn watch_file(&mut self, path: &Path) -> io::Result<()> {
        self.watcher
            .watch(path, RecursiveMode::NonRecursive)
            .map_err(to_io)
    }
}

impl Drop for FsWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // An idle debounce thread blocks without a timeout: wake it. A full queue wakes it
        // anyway.
        let _ = self.tx.try_send(Raw::Wake);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn to_io(e: notify::Error) -> io::Error {
    match e.kind {
        notify::ErrorKind::Io(io) => io,
        notify::ErrorKind::PathNotFound => {
            io::Error::new(io::ErrorKind::NotFound, "path not found")
        }
        notify::ErrorKind::MaxFilesWatch => io::Error::other(WatchLimit::Watches),
        _ => io::Error::other(e),
    }
}

const CREATED: u8 = 1;
const REMOVED: u8 = 2;
const MODIFIED: u8 = 4;

#[derive(Default)]
struct Pending {
    /// Path → bits seen; `first_created` when the first event for the path was a create.
    paths: BTreeMap<PathBuf, (u8, bool)>,
    renames: Vec<(PathBuf, PathBuf)>,
    /// An unpaired rename source (Windows reports From then To without a tracker).
    from: Option<(Option<usize>, PathBuf)>,
    rescan: BTreeSet<PathBuf>,
    /// This batch collapsed: new paths go straight to their directories.
    storm: bool,
    first: Option<Instant>,
    last: Option<Instant>,
}

struct Loop<'a> {
    cfg: &'a WatchConfig,
    root: &'a Path,
    stats: &'a WatchStats,
    filter: Filter,
    p: Pending,
}

impl Loop<'_> {
    fn touch(&mut self) {
        let now = Instant::now();
        self.p.first.get_or_insert(now);
        self.p.last = Some(now);
    }

    fn add_rescan(&mut self, dir: PathBuf) {
        if self.p.rescan.len() >= self.cfg.max_dirs {
            self.p.rescan.clear();
            self.p.rescan.insert(self.root.to_path_buf());
            return;
        }
        if self.p.rescan.contains(self.root) {
            return;
        }
        self.p.rescan.insert(dir);
    }

    /// Too many distinct paths: track their directories instead.
    fn collapse(&mut self) {
        self.stats.storms.fetch_add(1, Ordering::Relaxed);
        self.p.storm = true;
        let paths = std::mem::take(&mut self.p.paths);
        for (p, _) in paths {
            self.add_rescan(
                p.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.root.to_path_buf()),
            );
        }
        for (a, b) in std::mem::take(&mut self.p.renames) {
            for p in [a, b] {
                self.add_rescan(
                    p.parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| self.root.to_path_buf()),
                );
            }
        }
    }

    fn mark(&mut self, path: PathBuf, bit: u8) {
        if self.filter.drops(&path) {
            return;
        }
        self.touch();
        if self.p.storm {
            let dir = path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.root.to_path_buf());
            self.add_rescan(dir);
            return;
        }
        let n = self.p.paths.len();
        let slot = self.p.paths.entry(path).or_insert((0, bit == CREATED));
        slot.0 |= bit;
        if self.p.paths.len() > n {
            self.stats
                .peak_paths
                .fetch_max(self.p.paths.len() as u64, Ordering::Relaxed);
            if self.p.paths.len() > self.cfg.max_paths {
                self.collapse();
            }
        }
    }

    fn add(&mut self, ev: Event) {
        if ev.need_rescan() {
            self.touch();
            let dir = ev
                .paths
                .first()
                .cloned()
                .unwrap_or_else(|| self.root.to_path_buf());
            self.add_rescan(dir);
            return;
        }
        let tracker = ev.tracker();
        let mut paths = ev.paths;
        match ev.kind {
            EventKind::Create(_) => {
                for p in paths {
                    self.mark(p, CREATED);
                }
            }
            EventKind::Remove(_) => {
                for p in paths {
                    self.mark(p, REMOVED);
                }
            }
            EventKind::Modify(ModifyKind::Name(mode)) => match mode {
                RenameMode::Both if paths.len() == 2 => {
                    let to = paths.pop().unwrap_or_default();
                    let from = paths.pop().unwrap_or_default();
                    self.rename(from, to);
                }
                RenameMode::From => {
                    for p in paths {
                        self.p.from = Some((tracker, p.clone()));
                        self.mark(p, REMOVED);
                    }
                }
                RenameMode::To => {
                    for p in paths {
                        if let Some((t, from)) = self.p.from.take()
                            && t == tracker
                        {
                            self.rename(from, p.clone());
                        }
                        self.mark(p, CREATED);
                    }
                }
                _ => {
                    // Unpaired rename (FSEvents): final state decides.
                    for p in paths {
                        self.mark(p, MODIFIED);
                    }
                }
            },
            EventKind::Modify(_) | EventKind::Any | EventKind::Other => {
                for p in paths {
                    self.mark(p, MODIFIED);
                }
            }
            // A completed write is the most reliable "content changed" signal on inotify.
            EventKind::Access(AccessKind::Close(AccessMode::Write)) => {
                for p in paths {
                    self.mark(p, MODIFIED);
                }
            }
            EventKind::Access(_) => {}
        }
    }

    fn rename(&mut self, from: PathBuf, to: PathBuf) {
        if self.filter.drops(&from) && self.filter.drops(&to) {
            return;
        }
        if !self.p.renames.iter().any(|(a, b)| *a == from && *b == to) {
            self.p.renames.push((from.clone(), to.clone()));
        }
        self.mark(from, REMOVED);
        self.mark(to, CREATED);
    }

    fn due(&self, now: Instant) -> Option<Duration> {
        let (first, last) = (self.p.first?, self.p.last?);
        let at = (last + self.cfg.debounce).min(first + self.cfg.max_delay);
        Some(at.saturating_duration_since(now))
    }

    fn flush(&mut self) -> FsBatch {
        let p = std::mem::take(&mut self.p);
        let mut batch = FsBatch::default();
        // Rescan set: drop entries inside other entries.
        let mut rescan: Vec<PathBuf> = Vec::new();
        for r in p.rescan {
            if !rescan.last().is_some_and(|l| r.starts_with(l)) {
                rescan.push(r);
            }
        }
        let covered = |path: &Path| rescan.iter().any(|r| path.starts_with(r));
        let mut paths = p.paths;
        for (from, to) in p.renames {
            if covered(&from) && covered(&to) {
                continue;
            }
            let from_gone = std::fs::symlink_metadata(&from).is_err();
            let to_here = std::fs::symlink_metadata(&to).is_ok();
            let from_new = paths.get(&from).is_some_and(|s| s.1);
            if from_gone && to_here && !from_new {
                paths.remove(&from);
                paths.remove(&to);
                batch.changes.push(FsChange::Renamed { from, to });
            }
        }
        for (path, (bits, first_created)) in paths {
            if covered(&path) {
                continue;
            }
            let exists = std::fs::symlink_metadata(&path).is_ok();
            let change = match (exists, first_created) {
                (true, true) => FsChange::Created(path),
                (true, false) if bits & (REMOVED | CREATED) != 0 => FsChange::Created(path),
                (true, false) => FsChange::Modified(path),
                (false, true) => continue,
                (false, false) => FsChange::Removed(path),
            };
            batch.changes.push(change);
        }
        batch
            .changes
            .sort_by(|a, b| a.paths().next().cmp(&b.paths().next()));
        batch.rescan = rescan;
        batch
    }
}

fn debounce_loop(
    rx: Receiver<Raw>,
    cfg: WatchConfig,
    root: PathBuf,
    overflow: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    stats: Arc<WatchStats>,
    mut sink: impl FnMut(FsBatch),
) {
    let mut l = Loop {
        cfg: &cfg,
        root: &root,
        stats: &stats,
        filter: Filter::default(),
        p: Pending::default(),
    };
    loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        // Idle (nothing pending): block until the next event, filter or wake, with no
        // timer, so an idle project costs no wakeups (ZED-22). Otherwise wait until the
        // batch is due.
        let got = match l.due(Instant::now()) {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => rx.recv_timeout(wait),
        };
        match got {
            Ok(raw) => {
                let mut raw = Some(raw);
                // Drain what is queued without re-checking timers per event.
                while let Some(r) = raw.take() {
                    match r {
                        Raw::Event(ev) => l.add(ev),
                        Raw::Filter(f) => l.filter = f,
                        Raw::Wake => {}
                    }
                    raw = rx.try_recv().ok();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if overflow.swap(false, Ordering::AcqRel) {
            l.touch();
            l.p.rescan.clear();
            l.p.rescan.insert(root.clone());
            l.p.storm = true;
            l.p.paths.clear();
            l.p.renames.clear();
        }
        if l.due(Instant::now()).is_some_and(|d| d.is_zero()) {
            let batch = l.flush();
            if !batch.is_empty() {
                stats.batches.fetch_add(1, Ordering::Relaxed);
                sink(batch);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lp<'a>(cfg: &'a WatchConfig, root: &'a Path, stats: &'a WatchStats) -> Loop<'a> {
        Loop {
            cfg,
            root,
            stats,
            filter: Filter::default(),
            p: Pending::default(),
        }
    }

    #[test]
    fn coalesces_and_collapses() {
        let cfg = WatchConfig {
            max_paths: 4,
            max_dirs: 3,
            ..WatchConfig::default()
        };
        let root = PathBuf::from("/nonexistent-root");
        let stats = WatchStats::default();
        let mut l = lp(&cfg, &root, &stats);
        // Created then removed within the batch: nothing to report.
        l.add(
            Event::new(EventKind::Create(notify::event::CreateKind::File))
                .add_path(root.join("tmp")),
        );
        l.add(
            Event::new(EventKind::Remove(notify::event::RemoveKind::File))
                .add_path(root.join("tmp")),
        );
        l.add(
            Event::new(EventKind::Remove(notify::event::RemoveKind::File))
                .add_path(root.join("gone")),
        );
        let b = l.flush();
        assert_eq!(b.changes, [FsChange::Removed(root.join("gone"))]);
        // Storm: more than max_paths distinct paths become directory rescans.
        for d in ["a", "b"] {
            for i in 0..10 {
                l.add(
                    Event::new(EventKind::Create(notify::event::CreateKind::File))
                        .add_path(root.join(d).join(i.to_string())),
                );
            }
        }
        let b = l.flush();
        assert!(b.changes.is_empty());
        assert_eq!(b.rescan, [root.join("a"), root.join("b")]);
        // Too many directories: the root.
        for d in 0..10 {
            for i in 0..3 {
                l.add(
                    Event::new(EventKind::Create(notify::event::CreateKind::File))
                        .add_path(root.join(d.to_string()).join(i.to_string())),
                );
            }
        }
        let b = l.flush();
        assert_eq!(b.rescan, std::slice::from_ref(&root));
        // Filtered prefixes are dropped before counting.
        l.filter = Filter {
            drop_under: vec![root.join("_build")],
            keep: vec![],
        };
        for i in 0..100 {
            l.add(
                Event::new(EventKind::Create(notify::event::CreateKind::File))
                    .add_path(root.join("_build").join(i.to_string())),
            );
        }
        assert!(l.flush().is_empty());
    }
}
