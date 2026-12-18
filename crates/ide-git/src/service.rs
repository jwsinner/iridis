//! The git service: one background thread that owns a [`StatusEngine`], watches the
//! repository directory, and publishes [`Status`] snapshots (ADR 0224).
//!
//! ```text
//! ide-fs FsWatcher on the git dir (debounced 50/300 ms) ─┐
//! GUI: worktree_changed(&FsBatch) from ide-fs's service ─┼─► channel ─► service thread
//! GUI: refresh()                                         ─┘      coalesce everything queued,
//!                                                                 classify → Refresh,
//!                                                                 engine.refresh → sink(update)
//! ```
//!
//! What each event costs (classification in [`classify_git_path`]):
//!
//! | Changed | Refresh |
//! |---|---|
//! | `index` | re-read the index; if only stat data changed (someone ran `git status`), nothing else |
//! | `HEAD`, `refs/heads/*`, `packed-refs`, `MERGE_HEAD`, rebase state | `HEAD`, upstream, `HEAD`-tree diff if the tree changed |
//! | `refs/remotes/*` | upstream ahead/behind |
//! | `config`, `info/exclude`, `.gitignore`, `.gitattributes`, watcher overflow | everything |
//! | worktree files | only those paths (≤ 256, else everything) |
//! | `objects/`, `logs/`, `hooks/`, `*.lock` | nothing |
//!
//! With the project tree (P-02, ADR 0263: [`GitService::start_with_tree`],
//! [`GitService::tree_changed`]), a whole-worktree pass (the first status, `.gitignore`
//! edits, more than 256 changed paths) takes untracked files from ide-fs's tree instead of
//! walking the worktree a second time. The tree is used only while it is at least as new
//! as the ignore rules: after a change to `info/exclude` or the configuration, or a watcher
//! overflow, gix walks until the next tree arrives.
//!
//! Invariants: the sink is called only from the service thread, once per coalesced
//! refresh; nothing the service does writes to the repository; dropping the service stops
//! the thread and the watcher.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use ide_fs::ProjectTree;
use ide_fs::watch::{Filter, FsBatch, FsChange, FsWatcher, WATCH_MODE, WatchConfig, WatchMode};

use crate::repo::{GitError, Repo};
use crate::status::{Refresh, Status, StatusEngine, StatusOptions, scope_paths};

/// Service configuration.
#[derive(Clone, Debug, Default)]
pub struct ServiceConfig {
    /// Status options.
    pub status: StatusOptions,
    /// Debounce for events in the git directory (ide-fs's defaults: 50 ms quiet, 300 ms
    /// at most).
    pub watch: WatchConfig,
    /// Where the index stat data is saved when the service stops and read back when it
    /// starts ([`crate::statcache`], P-03; `None`: not saved).
    /// [`crate::statcache::default_dir`] is the user cache directory.
    pub stat_cache: Option<PathBuf>,
}

/// What the service publishes.
#[derive(Clone, Debug)]
pub enum GitUpdate {
    /// A new snapshot. When [`Status::bases_changed`] is set, open documents re-read their
    /// base ([`Repo::read_base`]).
    Status(Arc<Status>),
    /// A refresh failed (the previous snapshot stays valid). Typical cause: a repository
    /// half-way through a git operation.
    Error(GitError),
    /// The git directory could not be watched (e.g. the inotify watch limit): changes made
    /// by external git commands are then picked up only on [`GitService::refresh`] or
    /// worktree changes.
    WatchUnavailable(String),
}

enum Msg {
    GitDir(FsBatch),
    Worktree(Vec<PathBuf>, bool),
    Tree(Arc<ProjectTree>),
    Refresh,
    Stop,
}

/// A running git service for one repository.
pub struct GitService {
    repo: Repo,
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl GitService {
    /// Starts the service: the first full status is computed and published right away on
    /// the service thread.
    pub fn start(
        repo: Repo,
        config: ServiceConfig,
        sink: impl FnMut(GitUpdate) + Send + 'static,
    ) -> Result<GitService, GitError> {
        Self::start_impl(repo, config, None, sink)
    }

    /// [`start`](Self::start) with ide-fs's tree of the repository's top level: the first
    /// status takes untracked files from it instead of walking the worktree again (P-02).
    /// Keep it current with [`tree_changed`](Self::tree_changed).
    pub fn start_with_tree(
        repo: Repo,
        config: ServiceConfig,
        tree: Arc<ProjectTree>,
        sink: impl FnMut(GitUpdate) + Send + 'static,
    ) -> Result<GitService, GitError> {
        Self::start_impl(repo, config, Some(tree), sink)
    }

    fn start_impl(
        repo: Repo,
        config: ServiceConfig,
        tree: Option<Arc<ProjectTree>>,
        sink: impl FnMut(GitUpdate) + Send + 'static,
    ) -> Result<GitService, GitError> {
        let (tx, rx) = channel();
        let watch_tx = tx.clone();
        let thread_repo = repo.clone();
        let thread = std::thread::Builder::new()
            .name("ide-git".into())
            .spawn(move || run(thread_repo, config, rx, watch_tx, tree, sink))
            .map_err(|e| GitError::new(e.to_string()))?;
        Ok(GitService {
            repo,
            tx,
            thread: Some(thread),
        })
    }

    /// The repository.
    pub fn repo(&self) -> &Repo {
        &self.repo
    }

    /// Feeds a batch from ide-fs's project watcher (the GUI forwards every batch it gets).
    /// Changes under the git directory are ignored here (the service watches it itself).
    pub fn worktree_changed(&self, batch: &FsBatch) {
        if batch.is_empty() {
            return;
        }
        let mut paths = Vec::with_capacity(batch.changes.len() + batch.rescan.len());
        for c in &batch.changes {
            match c {
                FsChange::Created(p) | FsChange::Modified(p) | FsChange::Removed(p) => {
                    paths.push(p.clone())
                }
                FsChange::Renamed { from, to } => {
                    paths.push(from.clone());
                    paths.push(to.clone());
                }
            }
        }
        paths.extend(batch.rescan.iter().cloned());
        let _ = self.tx.send(Msg::Worktree(paths, false));
    }

    /// Worktree paths that changed (absolute), for callers without an `FsBatch`.
    pub fn paths_changed(&self, paths: Vec<PathBuf>) {
        let _ = self.tx.send(Msg::Worktree(paths, false));
    }

    /// The whole worktree may have changed (e.g. the GUI's watcher overflowed).
    pub fn worktree_rescan(&self) {
        let _ = self.tx.send(Msg::Worktree(Vec::new(), true));
    }

    /// A new snapshot of ide-fs's tree (forward every `WorkspaceEvent::Tree`, before the
    /// `Changes` batch that follows it). Costs nothing by itself; the next whole-worktree
    /// pass uses it.
    pub fn tree_changed(&self, tree: Arc<ProjectTree>) {
        let _ = self.tx.send(Msg::Tree(tree));
    }

    /// Re-reads everything (a "Refresh" command, or after the window regains focus on
    /// systems where watching is unavailable).
    pub fn refresh(&self) {
        let _ = self.tx.send(Msg::Refresh);
    }
}

impl Drop for GitService {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What a changed path inside the git directory means for status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitDirChange {
    /// Irrelevant (objects, logs, hooks, lock files, …).
    None,
    /// The index.
    Index,
    /// `HEAD`, local branches, `packed-refs`, operation state.
    Head,
    /// Remote-tracking refs.
    Refs,
    /// Configuration or repository-wide ignore rules: everything.
    All,
}

/// Classifies `path` (absolute) against the repository's directories.
pub fn classify_git_path(git_dir: &Path, common_dir: &Path, path: &Path) -> GitDirChange {
    let name = path.file_name().map(|n| n.to_string_lossy());
    if name.as_deref().is_some_and(|n| n.ends_with(".lock")) {
        return GitDirChange::None;
    }
    if let Ok(rel) = path.strip_prefix(git_dir) {
        let mut c = rel.components();
        let first = c.next().map(|c| c.as_os_str().to_string_lossy());
        match first.as_deref() {
            Some("index") if c.next().is_none() => return GitDirChange::Index,
            Some(
                "HEAD" | "MERGE_HEAD" | "CHERRY_PICK_HEAD" | "REVERT_HEAD" | "BISECT_LOG"
                | "rebase-merge" | "rebase-apply" | "sequencer",
            ) => return GitDirChange::Head,
            // Per-worktree configuration.
            Some("config.worktree") => return GitDirChange::All,
            _ => {}
        }
    }
    if let Ok(rel) = path.strip_prefix(common_dir) {
        let mut c = rel.components();
        let first = c.next().map(|c| c.as_os_str().to_string_lossy());
        match first.as_deref() {
            Some("packed-refs") => return GitDirChange::Head,
            Some("config") => return GitDirChange::All,
            Some("info") => {
                return if c.next().is_some_and(|n| n.as_os_str() == "exclude") {
                    GitDirChange::All
                } else {
                    GitDirChange::None
                };
            }
            Some("refs") => {
                let second = c.next().map(|c| c.as_os_str().to_string_lossy());
                return match second.as_deref() {
                    Some("heads") => GitDirChange::Head,
                    Some("remotes") => GitDirChange::Refs,
                    None => GitDirChange::Head,
                    _ => GitDirChange::None,
                };
            }
            _ => {}
        }
    }
    GitDirChange::None
}

/// Whether a worktree file's change affects how every path is classified.
fn is_rules_file(p: &Path) -> bool {
    matches!(
        p.file_name().and_then(|n| n.to_str()),
        Some(".gitignore" | ".gitattributes" | ".gitmodules")
    )
}

fn git_batch_refresh(repo: &Repo, batch: &FsBatch, out: &mut Refresh) {
    let info = repo.info();
    if !batch.rescan.is_empty() {
        out.all = true;
        return;
    }
    let mut add = |p: &Path| match classify_git_path(&info.git_dir, &info.common_dir, p) {
        GitDirChange::None => {}
        GitDirChange::Index => out.index = true,
        GitDirChange::Head => out.head = true,
        GitDirChange::Refs => out.refs = true,
        GitDirChange::All => out.all = true,
    };
    for c in &batch.changes {
        for p in c.paths() {
            add(p);
        }
    }
}

/// Directories to watch on Linux (non-recursive inotify): the git dir, the common dir,
/// and every directory under `refs/heads` and `refs/remotes` (branch names with `/` live
/// in subdirectories).
fn linux_watch_dirs(repo: &Repo) -> Vec<PathBuf> {
    let info = repo.info();
    let mut out = vec![info.git_dir.clone()];
    if info.common_dir != info.git_dir {
        out.push(info.common_dir.clone());
    }
    let refs = info.common_dir.join("refs");
    out.push(refs.clone());
    let mut stack = vec![refs.join("heads"), refs.join("remotes")];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            }
        }
        out.push(d);
        if out.len() > 4096 {
            break;
        }
    }
    out.sort();
    out
}

struct Watch {
    watcher: FsWatcher,
    watched: Vec<PathBuf>,
}

impl Watch {
    fn start(repo: &Repo, cfg: &WatchConfig, tx: Sender<Msg>) -> Result<Watch, String> {
        let info = repo.info();
        // The common dir contains a linked worktree's private dir (`worktrees/<name>`)
        // and a submodule's own; on recursive systems one watch covers both.
        let root = match WATCH_MODE {
            WatchMode::Recursive => info.common_dir.clone(),
            WatchMode::PerDirectory => info.git_dir.clone(),
        };
        let watcher = FsWatcher::new(&root, cfg.clone(), move |b| {
            let _ = tx.send(Msg::GitDir(b));
        })
        .map_err(|e| e.to_string())?;
        if WATCH_MODE == WatchMode::Recursive {
            let mut drop_under: Vec<PathBuf> =
                ["objects", "logs", "hooks", "lfs", "rr-cache", "modules"]
                    .iter()
                    .map(|d| root.join(d))
                    .collect();
            drop_under.sort();
            watcher.set_filter(Filter {
                drop_under,
                keep: Vec::new(),
            });
        }
        let mut w = Watch {
            watcher,
            watched: vec![root],
        };
        w.sync(repo)?;
        Ok(w)
    }

    /// Adds watches for ref directories created since the last call (Linux).
    fn sync(&mut self, repo: &Repo) -> Result<(), String> {
        if WATCH_MODE == WatchMode::Recursive {
            return Ok(());
        }
        for d in linux_watch_dirs(repo) {
            if self.watched.binary_search(&d).is_ok() {
                continue;
            }
            self.watcher.watch_file(&d).map_err(|e| e.to_string())?;
            let at = self.watched.partition_point(|w| w < &d);
            self.watched.insert(at, d);
        }
        Ok(())
    }
}

fn run(
    repo: Repo,
    config: ServiceConfig,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    mut tree: Option<Arc<ProjectTree>>,
    mut sink: impl FnMut(GitUpdate),
) {
    let mut engine = StatusEngine::new(&repo, config.status.clone());
    if let Some(dir) = &config.stat_cache {
        engine.load_stats(dir);
    }
    let save = |engine: &StatusEngine| {
        if let Some(dir) = &config.stat_cache {
            let _ = engine.save_stats(dir);
        }
    };
    let mut watch = match Watch::start(&repo, &config.watch, tx) {
        Ok(w) => Some(w),
        Err(e) => {
            sink(GitUpdate::WatchUnavailable(e));
            None
        }
    };
    let mut latest: Option<Arc<Status>> = None;
    let mut pending = Refresh::all();
    let mut abs: Vec<PathBuf> = Vec::new();
    // Whether the tree's ignore flags are current.
    let mut tree_current = tree.is_some();
    loop {
        if !pending.is_empty() || !abs.is_empty() {
            if !abs.is_empty() {
                pending
                    .paths
                    .extend(scope_paths(latest.as_deref(), &repo, &abs));
                abs.clear();
            }
            let what = std::mem::take(&mut pending);
            let result = match tree.as_deref().filter(|_| tree_current) {
                Some(t) => engine.refresh_with_tree(&what, t),
                None => engine.refresh(&what),
            };
            match result {
                Ok(st) => {
                    let st = Arc::new(st);
                    latest = Some(st.clone());
                    sink(GitUpdate::Status(st));
                }
                Err(e) => sink(GitUpdate::Error(e)),
            }
            if (what.all || what.head || what.refs)
                && let Some(w) = watch.as_mut()
                && let Err(e) = w.sync(&repo)
            {
                sink(GitUpdate::WatchUnavailable(e));
            }
        }
        // Block for the next message, then take everything else already queued.
        let Ok(first) = rx.recv() else {
            save(&engine);
            return;
        };
        let mut next = Some(first);
        while let Some(msg) = next.take().or_else(|| rx.try_recv().ok()) {
            match msg {
                Msg::Stop => {
                    save(&engine);
                    return;
                }
                Msg::Refresh => pending.all = true,
                Msg::Tree(t) => {
                    tree = Some(t);
                    tree_current = true;
                }
                Msg::GitDir(b) => {
                    let was_all = pending.all;
                    git_batch_refresh(&repo, &b, &mut pending);
                    if pending.all && !was_all {
                        // `info/exclude`, configuration or an overflow: the tree's ignore
                        // flags may be stale until ide-fs walks again.
                        tree_current = false;
                    }
                }
                Msg::Worktree(paths, all) => {
                    pending.worktree |= all;
                    if all {
                        tree_current = false;
                    }
                    let git_dir = &repo.info().git_dir;
                    for p in paths {
                        if p.starts_with(git_dir) || p.components().any(|c| c.as_os_str() == ".git")
                        {
                            continue;
                        }
                        if is_rules_file(&p) {
                            if p.file_name().is_some_and(|n| n == ".gitattributes") {
                                pending.all = true;
                            } else {
                                pending.worktree = true;
                            }
                        }
                        abs.push(p);
                    }
                }
            }
        }
        if pending.all || pending.worktree || pending.index {
            abs.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_git_paths() {
        let g = Path::new("/r/.git");
        let w = Path::new("/r/.git/worktrees/x");
        let c = |gd: &Path, p: &str| classify_git_path(gd, g, Path::new(p));
        assert_eq!(c(g, "/r/.git/index"), GitDirChange::Index);
        assert_eq!(c(g, "/r/.git/index.lock"), GitDirChange::None);
        assert_eq!(c(g, "/r/.git/HEAD"), GitDirChange::Head);
        assert_eq!(c(g, "/r/.git/refs/heads/feature/x"), GitDirChange::Head);
        assert_eq!(c(g, "/r/.git/refs/remotes/origin/main"), GitDirChange::Refs);
        assert_eq!(c(g, "/r/.git/refs/tags/v1"), GitDirChange::None);
        assert_eq!(c(g, "/r/.git/packed-refs"), GitDirChange::Head);
        assert_eq!(c(g, "/r/.git/config"), GitDirChange::All);
        assert_eq!(c(g, "/r/.git/info/exclude"), GitDirChange::All);
        assert_eq!(c(g, "/r/.git/objects/ab/cdef"), GitDirChange::None);
        assert_eq!(c(g, "/r/.git/logs/HEAD"), GitDirChange::None);
        assert_eq!(c(g, "/r/.git/rebase-merge/done"), GitDirChange::Head);
        // Linked worktree: private index and HEAD, shared refs.
        assert_eq!(c(w, "/r/.git/worktrees/x/index"), GitDirChange::Index);
        assert_eq!(c(w, "/r/.git/worktrees/x/HEAD"), GitDirChange::Head);
        assert_eq!(c(w, "/r/.git/refs/heads/main"), GitDirChange::Head);
        assert_eq!(c(w, "/r/.git/index"), GitDirChange::None);
    }
}
