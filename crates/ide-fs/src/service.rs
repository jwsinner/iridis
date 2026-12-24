//! Walk, watcher and refresh on one background thread, publishing tree snapshots
//! (ADR 0141, 0143): what the GUI runs per open folder.
//!
//! ```text
//! FsWorkspace::open(root)              ──► thread "ide-fs": walk, watch, then loop:
//!   commands (load/unload/refresh) ──►     FsBatch from the watcher ─► dirty dirs ─►
//!                                          ProjectTree::refresh ─► sync watches
//! try_recv() ◄── WorkspaceEvent::{Tree(Arc<ProjectTree>), Changes(FsBatch), Warning}
//!                 + wake() after each send, so the UI thread polls only when told
//! ```
//!
//! Invariants: the thread is the only owner of the mutable state; the UI only ever sees
//! complete, immutable snapshots; one `Tree` event per batch of changes, however many files
//! changed (storms become a few directory refreshes); `Changes` follows the `Tree` that
//! already reflects it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::snapshot::{self, ChangeSource, ColdReason, Outcome, Restat, TreeCache};
use crate::walk::{DirtyDir, EntryId, ProjectTree, Refresh, WalkOptions, walk_with_rules};
use crate::watch::{Filter, FsBatch, FsChange, FsWatcher, WATCH_MODE, WatchConfig, WatchMode};

/// What the workspace thread reports.
#[derive(Debug)]
pub enum WorkspaceEvent {
    /// A new tree (the first one after the initial walk, then after every refresh that
    /// changed something).
    Tree(Arc<ProjectTree>),
    /// Changes on disk; pass to [`crate::docs::decide_batch`] for open documents.
    Changes(FsBatch),
    /// Something the user should know (watch limit reached, root unreadable).
    Warning(String),
}

enum Cmd {
    Batch(FsBatch),
    Load(EntryId),
    Unload(EntryId),
    Refresh(PathBuf),
    Keep(Vec<PathBuf>),
    Stop,
}

/// A project root walked and watched on a background thread.
pub struct FsWorkspace {
    tx: Sender<Cmd>,
    rx: Receiver<WorkspaceEvent>,
    thread: Option<JoinHandle<()>>,
    outcome: Arc<OnceLock<Outcome>>,
}

/// Where a workspace saves its tree on close and how the saved tree is validated on the
/// next open ([`crate::snapshot`], ADR 0301).
pub struct Persist {
    /// Saved trees.
    pub cache: TreeCache,
    /// What changed while closed.
    pub source: Box<dyn ChangeSource + Send>,
}

impl Default for Persist {
    /// The user cache directory, validated by [`Restat`].
    fn default() -> Self {
        Persist {
            cache: TreeCache::default(),
            source: Box::new(Restat),
        }
    }
}

impl FsWorkspace {
    /// Starts walking and watching `root`. `wake` is called (from the workspace thread)
    /// after each event is queued; the UI then drains [`try_recv`](Self::try_recv).
    pub fn open(
        root: &Path,
        opts: WalkOptions,
        watch: WatchConfig,
        wake: impl Fn() + Send + 'static,
    ) -> FsWorkspace {
        Self::open_with(root, opts, watch, None, wake)
    }

    /// [`open`](Self::open), starting from the tree saved by the last session when it
    /// validates, and saving the tree when the workspace is dropped. The first
    /// [`WorkspaceEvent::Tree`] is then the validated tree, identical to a walk's.
    pub fn open_with(
        root: &Path,
        mut opts: WalkOptions,
        watch: WatchConfig,
        persist: Option<Persist>,
        wake: impl Fn() + Send + 'static,
    ) -> FsWorkspace {
        if persist.is_some() {
            opts.dir_stamps = true;
        }
        let (tx, cmd_rx) = channel::<Cmd>();
        let (ev_tx, rx) = channel::<WorkspaceEvent>();
        let root = root.to_path_buf();
        let batch_tx = tx.clone();
        let outcome = Arc::new(OnceLock::new());
        let out = outcome.clone();
        let thread = std::thread::Builder::new()
            .name("ide-fs".into())
            .spawn(move || {
                let ctx = Ctx {
                    root,
                    opts,
                    watch,
                    persist,
                    outcome: out,
                };
                run(ctx, cmd_rx, batch_tx, ev_tx, wake)
            })
            .ok();
        FsWorkspace {
            tx,
            rx,
            thread,
            outcome,
        }
    }

    /// How the first tree was obtained (set before the first [`WorkspaceEvent::Tree`]).
    pub fn outcome(&self) -> Option<Outcome> {
        self.outcome.get().copied()
    }

    /// The next event, if any.
    pub fn try_recv(&self) -> Option<WorkspaceEvent> {
        self.rx.try_recv().ok()
    }

    /// The next event, waiting at most `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<WorkspaceEvent> {
        self.rx.recv_timeout(timeout).ok()
    }

    /// Walk an unloaded directory (`deps/`, `_build/`, an ignored or lazy folder) and keep
    /// it loaded.
    pub fn load_subtree(&self, id: EntryId) {
        let _ = self.tx.send(Cmd::Load(id));
    }

    /// Stop showing a loaded directory's contents.
    pub fn unload_subtree(&self, id: EntryId) {
        let _ = self.tx.send(Cmd::Unload(id));
    }

    /// Re-read a directory now (after a create, rename or delete done through
    /// [`crate::ops`], so the tree updates without waiting for the watcher's debounce).
    pub fn refresh(&self, dir: PathBuf) {
        let _ = self.tx.send(Cmd::Refresh(dir));
    }

    /// Paths reported even when they are under an unloaded directory (open documents).
    pub fn keep_watching(&self, paths: Vec<PathBuf>) {
        let _ = self.tx.send(Cmd::Keep(paths));
    }
}

impl Drop for FsWorkspace {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Dirty directories for a batch.
pub fn dirty_dirs(tree: &ProjectTree, batch: &FsBatch) -> Vec<DirtyDir> {
    let mut out = Vec::new();
    for r in &batch.rescan {
        if r == tree.root() {
            out.push(DirtyDir {
                dir: EntryId::ROOT,
                mode: Refresh::Deep,
            });
        } else if let Some(ix) = tree.find(r).filter(|&i| tree.entry(i).is_dir) {
            out.push(DirtyDir {
                dir: tree.entry(ix).id,
                mode: Refresh::Deep,
            });
        } else if let Some(d) = tree.dirty_for(r) {
            out.push(d);
        }
    }
    for c in &batch.changes {
        let structural = match c {
            FsChange::Modified(p) => {
                // Content changes do not change the tree, except ignore files.
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name == ".gitignore" || name == ".ignore"
            }
            _ => true,
        };
        if structural {
            out.extend(c.paths().filter_map(|p| tree.dirty_for(p)));
        }
    }
    out.sort_by_key(|d| (d.dir, std::cmp::Reverse(d.mode)));
    out.dedup_by_key(|d| d.dir);
    out
}

struct State {
    tree: Arc<ProjectTree>,
    watcher: Option<FsWatcher>,
    keep: Vec<PathBuf>,
    ev: Sender<WorkspaceEvent>,
}

impl State {
    fn publish(&self, e: WorkspaceEvent, wake: &dyn Fn()) {
        let _ = self.ev.send(e);
        wake();
    }

    /// Refreshes `dirty` and installs the result.
    fn apply(&mut self, dirty: &[DirtyDir], wake: &dyn Fn()) {
        if dirty.is_empty() {
            return;
        }
        if let Ok(next) = self.tree.refresh(dirty) {
            self.install(next, wake);
        }
    }

    /// Re-syncs watches (re-reading newly watched directories once, for files created
    /// between their walk and their watch), updates the event filter, publishes the tree if
    /// it changed. A refreshed tree's watches follow its [`ProjectTree::delta`], so the cost
    /// is the directories that changed, not the tree's size.
    fn install(&mut self, mut next: ProjectTree, wake: &dyn Fn()) {
        if let Some(w) = &mut self.watcher {
            let mut filter = !next.delta().incremental || next.delta().unloaded_changed;
            let mut full = !next.delta().incremental;
            // Re-reading a newly watched directory can find directories created meanwhile,
            // which need watches in turn; a few rounds catch any realistic burst, the
            // watcher's own events the rest.
            for _ in 0..4 {
                let added = match if full {
                    w.sync_dirs(&next)
                } else {
                    w.apply_delta(next.delta())
                } {
                    Ok(a) => a,
                    Err(e) => {
                        let _ = self.ev.send(WorkspaceEvent::Warning(e.to_string()));
                        Vec::new()
                    }
                };
                let again: Vec<DirtyDir> = added
                    .iter()
                    .filter_map(|p| {
                        if p == next.root() {
                            return Some(EntryId::ROOT);
                        }
                        next.find(p).map(|ix| next.entry(ix).id)
                    })
                    .map(|dir| DirtyDir {
                        dir,
                        mode: Refresh::Shallow,
                    })
                    .collect();
                if again.is_empty() {
                    break;
                }
                match next.refresh(&again) {
                    Ok(t) => next = t,
                    Err(_) => break,
                }
                filter |= next.delta().unloaded_changed;
                full = false;
            }
            if WATCH_MODE == WatchMode::Recursive && filter {
                w.set_filter(Filter::for_tree(&next, &self.keep));
            }
        }
        let changed = !next.same_content(&self.tree);
        self.tree = Arc::new(next);
        if changed {
            self.publish(WorkspaceEvent::Tree(self.tree.clone()), wake);
        }
    }
}

struct Ctx {
    root: PathBuf,
    opts: WalkOptions,
    watch: WatchConfig,
    persist: Option<Persist>,
    outcome: Arc<OnceLock<Outcome>>,
}

fn run(
    ctx: Ctx,
    cmds: Receiver<Cmd>,
    batch_tx: Sender<Cmd>,
    ev: Sender<WorkspaceEvent>,
    wake: impl Fn() + Send + 'static,
) {
    let Ctx {
        root,
        opts,
        watch,
        mut persist,
        outcome,
    } = ctx;
    let wake: &dyn Fn() = &wake;
    // Recursive watchers start before the walk, so nothing between the two is missed.
    let start_watcher = || {
        let tx = batch_tx.clone();
        FsWatcher::new(&root, watch.clone(), move |b| {
            let _ = tx.send(Cmd::Batch(b));
        })
    };
    let mut watcher = None;
    let mut warning = None;
    if WATCH_MODE == WatchMode::Recursive {
        match start_watcher() {
            Ok(w) => watcher = Some(w),
            Err(e) => warning = Some(e.to_string()),
        }
    }
    let repo = snapshot::discover_rules(&root, &opts);
    // A warm open on a per-directory watcher: the tree was validated before its watches
    // existed, so after adding them every directory is stated again (not re-listed).
    let mut restat_after_watch = false;
    let opened = match persist.as_mut() {
        None => {
            walk_with_rules(&root, &opts, repo).map(|t| (t, Outcome::Cold(ColdReason::Disabled)))
        }
        Some(p) => match p.cache.load(&root, &opts, repo.clone()) {
            Err(r) => walk_with_rules(&root, &opts, repo).map(|t| (t, Outcome::Cold(r))),
            Ok(saved) => {
                // Per-directory watches are added after the validated tree is published
                // (one inotify watch per directory costs more than the validation itself:
                // 4.4 ms against 0.9 ms on phoenix-with-deps), then every directory is
                // stated once more; see `restat_after_watch` (P-06, ADR 0354).
                match snapshot::validate(saved, p.source.as_mut()) {
                    Ok((Some(t), o)) => {
                        restat_after_watch = WATCH_MODE == WatchMode::PerDirectory;
                        Ok((t, o))
                    }
                    Ok((None, o)) => walk_with_rules(&root, &opts, repo).map(|t| (t, o)),
                    Err(_) => walk_with_rules(&root, &opts, repo)
                        .map(|t| (t, Outcome::Cold(ColdReason::Rejected))),
                }
            }
        },
    };
    let tree = match opened {
        Ok((t, o)) => {
            let _ = outcome.set(o);
            Arc::new(t)
        }
        Err(e) => {
            let mut msg = String::from("could not read the folder: ");
            msg.push_str(&e.to_string());
            let _ = ev.send(WorkspaceEvent::Warning(msg));
            wake();
            return;
        }
    };
    let _ = ev.send(WorkspaceEvent::Tree(tree.clone()));
    wake();
    if WATCH_MODE == WatchMode::PerDirectory && watcher.is_none() {
        match start_watcher() {
            Ok(w) => watcher = Some(w),
            Err(e) => warning = Some(e.to_string()),
        }
    }
    let mut st = State {
        tree,
        watcher,
        keep: Vec::new(),
        ev,
    };
    if let Some(w) = warning {
        st.publish(WorkspaceEvent::Warning(w), wake);
    }
    // Initial watch sync. Per-directory watches exist only after the first tree. After a
    // walk every directory is re-read once when its watch is added (inside `install`).
    // After a warm open a `stat` per directory is enough: a directory whose listing
    // changed between the validation's `stat` and its watch has a new stamp (or a racy
    // one, which is never trusted), and is refreshed like any dirty directory.
    match WATCH_MODE {
        WatchMode::PerDirectory if restat_after_watch && st.watcher.is_some() => {
            if let Some(w) = st.watcher.as_mut()
                && let Err(e) = w.sync_dirs(&st.tree)
            {
                st.publish(WorkspaceEvent::Warning(e.to_string()), wake);
            }
            match Restat.changes(&st.tree, None) {
                snapshot::Changes::Dirs { dirty, .. } => st.apply(&dirty, wake),
                snapshot::Changes::Gap => {
                    let t = (*st.tree).clone();
                    st.install(t, wake);
                }
            }
        }
        WatchMode::PerDirectory if st.watcher.is_some() => {
            let t = (*st.tree).clone();
            st.install(t, wake);
        }
        _ => {
            if let Some(w) = &st.watcher {
                w.set_filter(Filter::for_tree(&st.tree, &[]));
            }
        }
    }
    loop {
        let cmd = match cmds.recv_timeout(Duration::from_secs(3600)) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                save(&mut persist, &st.tree);
                return;
            }
        };
        match cmd {
            Cmd::Stop => {
                save(&mut persist, &st.tree);
                return;
            }
            Cmd::Batch(b) => {
                let dirty = dirty_dirs(&st.tree, &b);
                st.apply(&dirty, wake);
                // A kept file outside the tree is watched by itself (its inode, on Linux): an
                // atomic replace ends that watch, so arm it again on the new file (VSC-08).
                if WATCH_MODE != WatchMode::Recursive
                    && let Some(w) = &mut st.watcher
                {
                    for p in &st.keep {
                        if b.touches(p) && st.tree.find(p).is_none() {
                            let _ = w.watch_file(p);
                        }
                    }
                }
                st.publish(WorkspaceEvent::Changes(b), wake);
            }
            Cmd::Load(id) => {
                if let Ok(t) = st.tree.load_subtree(id) {
                    st.install(t, wake);
                }
            }
            Cmd::Unload(id) => {
                if let Ok(t) = st.tree.unload_subtree(id) {
                    st.install(t, wake);
                }
            }
            Cmd::Refresh(dir) => {
                let d = if dir == st.tree.root() {
                    Some(DirtyDir {
                        dir: EntryId::ROOT,
                        mode: Refresh::Shallow,
                    })
                } else {
                    st.tree.find(&dir).map(|ix| DirtyDir {
                        dir: st.tree.entry(ix).id,
                        mode: Refresh::Shallow,
                    })
                };
                if let Some(d) = d {
                    st.apply(&[d], wake);
                }
            }
            Cmd::Keep(paths) => {
                st.keep = paths;
                if let Some(w) = &mut st.watcher {
                    if WATCH_MODE == WatchMode::Recursive {
                        w.set_filter(Filter::for_tree(&st.tree, &st.keep));
                    } else {
                        for p in &st.keep {
                            if st.tree.find(p).is_none() {
                                let _ = w.watch_file(p);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Saves the tree for the next open (errors are not worth reporting at close: the next
/// open walks).
fn save(persist: &mut Option<Persist>, tree: &ProjectTree) {
    if let Some(p) = persist {
        let cursor = p.source.cursor(tree.root());
        let _ = p.cache.save(tree, cursor.as_ref());
    }
}
