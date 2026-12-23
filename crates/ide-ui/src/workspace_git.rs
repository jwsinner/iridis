//! The open folder's git repository (C-09 GUI, `crates/ide-git/README.md` checklist;
//! ADRs 0220–0225, 0263, 0320–0322): discovery off the UI thread, the status service fed
//! with ide-fs's tree and watcher batches, the branch in the status bar, badges in the
//! Files navigator, the CHANGES list, change markers in open tabs, and diffs.
//!
//! The service's thread posts every `GitUpdate` to an async channel; one UI task drains
//! it, keeps the newest status, and asks for one background job that turns the snapshot
//! into badges and rows. Nothing proportional to the tree runs per frame or on the UI
//! thread. Status is read in-process (ADR 0223), so it runs in untrusted folders too;
//! clean/smudge filter drivers run only when trusted. The writes, blame and history run
//! the installed git on the user's command (`workspace_git_ops`, C-09b).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use ide_fs::ProjectTree;
use ide_fs::watch::FsBatch;
use ide_git::{
    BaseRead, BaseSide, Discovery, GitService, GitUpdate, OpenOptions, Repo, ServiceConfig, Status,
};

use super::Workspace;
use crate::diff_view::{Computed, DiffView, DiffViewEvent, Kind};
use crate::git_ui::changes::{ChangesEvent, ChangesPanel, DiffKind, State};
use crate::git_ui::{Badges, GitView, branch_label, change_rows};
use crate::perf;

/// The folder's git state.
pub(super) struct GitUi {
    /// Bumped per folder or trust change: late results of an older one are dropped.
    generation: u64,
    /// The discovered repository (`None`: none, bare, or not yet).
    pub repo: Option<Repo>,
    service: Option<GitService>,
    /// The newest snapshot.
    pub status: Option<Arc<Status>>,
    drain: Option<Task<()>>,
    discover: Option<Task<()>>,
    /// No repository: watch for `<root>/.git` appearing (`git init` in the terminal).
    no_repo_poll: Option<Task<()>>,
    view_task: Option<Task<()>>,
    view_again: bool,
    watch_noted: bool,
    /// The CHANGES navigator.
    pub changes: Entity<ChangesPanel>,
    /// Git writes and history (C-09b).
    pub(super) ops: super::git_ops_flow::GitOps,
    _sub: Subscription,
}

impl GitUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> GitUi {
        let changes = cx.new(ChangesPanel::new);
        let sub = cx.subscribe_in(
            &changes,
            window,
            |this, _, ev: &ChangesEvent, window, cx| match ev {
                ChangesEvent::Diff(path, kind) => {
                    this.git_open_diff(path.clone(), *kind, None, window, cx)
                }
                ChangesEvent::Open(path) => this.open_file(path.clone(), None, window, cx),
                ChangesEvent::Reveal(path) => this.reveal_in_files(path.clone(), window, cx),
                ChangesEvent::Refresh => this.git_refresh(cx),
                ChangesEvent::Stage(t) => this.git_stage(t.clone(), window, cx),
                ChangesEvent::Unstage(t) => this.git_unstage(t.clone(), window, cx),
                ChangesEvent::Discard(t) => this.git_discard_files(t.clone(), window, cx),
                ChangesEvent::Commit { message, amend } => {
                    this.git_commit(message.clone(), *amend, window, cx)
                }
                ChangesEvent::AmendToggled(on) => this.git_amend_toggled(*on, window, cx),
                ChangesEvent::Cancel => this.git_cancel(),
            },
        );
        GitUi {
            generation: 0,
            repo: None,
            service: None,
            status: None,
            drain: None,
            discover: None,
            no_repo_poll: None,
            view_task: None,
            view_again: false,
            watch_noted: false,
            changes,
            ops: Default::default(),
            _sub: sub,
        }
    }
}

impl Workspace {
    /// A folder was opened (or its trust changed): forget the previous repository and
    /// discover this one's off the UI thread.
    pub(super) fn git_open(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.git_close(cx);
        let generation = self.git.generation;
        let trusted = self.trust_ui.trusted;
        self.git
            .changes
            .update(cx, |c, cx| c.set_trusted(trusted, cx));
        // Filter drivers (clean/smudge) are project-configured programs: trusted only
        // (ADR 0223; the C-09 README step 1).
        let options = OpenOptions {
            filter_drivers: self.trust_ui.trusted,
            ..OpenOptions::default()
        };
        self.git.discover = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { Repo::discover(&root, &options) })
                .await;
            this.update(cx, |this, cx| this.git_discovered(generation, found, cx))
                .ok();
        }));
    }

    /// A folder without a repository: `git init` (in the TERMINAL, say) creates
    /// `<root>/.git`, which the file watcher drops with everything under it (it is never
    /// in the tree). One `stat` every few seconds, off the UI thread, while there is no
    /// repository, then discover again (F-03a: the status bar never showed the new
    /// repository until the folder was reopened).
    fn git_poll_for_repository(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let dot_git = root.join(".git");
        self.git.no_repo_poll = Some(cx.spawn(async move |this, cx| {
            // A `.git` already there that is not a repository: nothing will change by itself.
            let p = dot_git.clone();
            if cx
                .background_executor()
                .spawn(async move { p.exists() })
                .await
            {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(3))
                    .await;
                let p = dot_git.clone();
                let exists = cx
                    .background_executor()
                    .spawn(async move { p.exists() })
                    .await;
                if exists {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                if this.git.generation == generation && this.root.as_ref() == Some(&root) {
                    log::info!("git: {} appeared", root.join(".git").display());
                    this.git_open(root, cx);
                }
            })
            .ok();
        }));
    }

    /// Drops the service (off the UI thread: its drop joins the thread) and every view of it.
    pub(super) fn git_close(&mut self, cx: &mut Context<Self>) {
        self.git.generation += 1;
        self.git.discover = None;
        self.git.no_repo_poll = None;
        self.git.drain = None;
        self.git.view_task = None;
        self.git.view_again = false;
        self.git.repo = None;
        self.git.status = None;
        self.git.watch_noted = false;
        if let Some(s) = self.git.service.take() {
            cx.background_executor()
                .spawn(async move { drop(s) })
                .detach();
        }
        self.git
            .changes
            .update(cx, |c, cx| c.set_state(State::Waiting, cx));
        self.file_tree.update(cx, |t, cx| t.set_git(None, cx));
        self.status.update(cx, |s, cx| s.set_git(None, cx));
    }

    /// Trust was granted or revoked: filter drivers follow it, so start over.
    pub(super) fn git_trust_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.root.clone() {
            self.git_open(root, cx);
        }
    }

    fn git_discovered(
        &mut self,
        generation: u64,
        found: Result<Discovery, ide_git::GitError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.git.generation {
            return;
        }
        let state = match found {
            Ok(Discovery::NoRepository) => {
                log::info!("git: no repository");
                self.git_poll_for_repository(generation, cx);
                State::NoRepository
            }
            Ok(Discovery::Bare { git_dir }) => {
                log::info!("git: bare repository at {}", git_dir.display());
                self.status.update(cx, |s, cx| {
                    s.notice("Bare git repository: no working tree".into(), cx)
                });
                State::Bare
            }
            Ok(Discovery::Found(repo)) => {
                let i = repo.info();
                log::info!(
                    "git: {} ({:?}{})",
                    i.workdir.display(),
                    i.kind,
                    if i.project_prefix.is_empty() {
                        String::new()
                    } else {
                        format!(", project in {}", i.project_prefix)
                    }
                );
                self.git.repo = Some(repo);
                self.git_maybe_start(cx);
                return;
            }
            Err(e) => {
                log::warn!("git: {e}");
                State::Failed(e.to_string().into())
            }
        };
        self.git.changes.update(cx, |c, cx| c.set_state(state, cx));
    }

    /// Starts the service once both the repository and the first tree are there (the tree
    /// spares the second walk, ADR 0263; a project inside a bigger repository uses the
    /// service's own walk).
    pub(super) fn git_maybe_start(&mut self, cx: &mut Context<Self>) {
        if self.git.service.is_some() {
            return;
        }
        let (Some(repo), Some(tree)) = (self.git.repo.clone(), self.tree.clone()) else {
            return;
        };
        let (tx, rx) = async_channel::unbounded::<GitUpdate>();
        let sink = move |u: GitUpdate| {
            let _ = tx.try_send(u);
        };
        // The index stat data survives restarts (P-03, ADR 0302).
        let config = ServiceConfig {
            stat_cache: stat_cache_dir(),
            ..ServiceConfig::default()
        };
        let whole = repo.info().project_prefix.is_empty() && repo.info().workdir == tree.root();
        let started = if whole {
            GitService::start_with_tree(repo, config, tree, sink)
        } else {
            GitService::start(repo, config, sink)
        };
        match started {
            Ok(s) => self.git.service = Some(s),
            Err(e) => {
                log::warn!("git: the status service did not start: {e}");
                self.git.changes.update(cx, |c, cx| {
                    c.set_state(State::Failed(e.to_string().into()), cx)
                });
                return;
            }
        }
        let generation = self.git.generation;
        self.git.drain = Some(cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(u) = rx.try_recv() {
                    batch.push(u);
                }
                if this
                    .update(cx, |this, cx| this.git_updates(generation, batch, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// A new tree snapshot: the service classifies the next batch against it, and the
    /// badges are rebuilt for it (entry IDs are stable; new entries may carry a state).
    pub(super) fn git_tree(&mut self, tree: &Arc<ProjectTree>, cx: &mut Context<Self>) {
        match &self.git.service {
            Some(s) => {
                s.tree_changed(tree.clone());
                self.git_rebuild_view(cx);
            }
            None => self.git_maybe_start(cx),
        }
    }

    /// A watcher batch of the project (editor saves included).
    pub(super) fn git_disk_changed(&mut self, batch: &FsBatch) {
        if let Some(s) = &self.git.service {
            s.worktree_changed(batch);
        }
    }

    /// Re-read everything now.
    pub(super) fn git_refresh(&mut self, cx: &mut Context<Self>) {
        match &self.git.service {
            Some(s) => s.refresh(),
            None => {
                if let Some(root) = self.root.clone() {
                    self.git_open(root, cx);
                }
            }
        }
    }

    /// The window was activated: without a git-directory watcher, refresh on focus.
    pub(super) fn git_window_activated(&mut self) {
        if self.git.watch_noted
            && let Some(s) = &self.git.service
        {
            s.refresh();
        }
    }

    fn git_updates(&mut self, generation: u64, batch: Vec<GitUpdate>, cx: &mut Context<Self>) {
        if generation != self.git.generation {
            return;
        }
        let mut newest = None;
        let mut bases_changed = false;
        for u in batch {
            match u {
                GitUpdate::Status(s) => {
                    bases_changed |= s.bases_changed;
                    newest = Some(s);
                }
                GitUpdate::Error(e) => {
                    log::warn!("git: refresh failed: {e}");
                    if self.git.status.is_none() {
                        self.git.changes.update(cx, |c, cx| {
                            c.set_state(State::Failed(e.to_string().into()), cx)
                        });
                    }
                }
                GitUpdate::WatchUnavailable(why) => {
                    if !self.git.watch_noted {
                        self.git.watch_noted = true;
                        log::warn!(
                            "git: the repository directory is not watched ({why}); external \
                             git commands show up on the next change or when the window \
                             regains focus"
                        );
                    }
                }
            }
        }
        let Some(status) = newest else { return };
        let first = self.git.status.is_none();
        if first {
            log::info!(
                "git: first status, {} entries, generation {}",
                status.len(),
                status.generation
            );
        }
        // The status bar's branch and count change with the badges and rows, in
        // `git_view_built`: one redraw per update, so a frame drawing the count cannot hold
        // up applying the view (P-07, ADR 0393).
        perf::diag_line(format_args!("git: status {} applied", status.generation));
        self.git.status = Some(status);
        if first || bases_changed {
            let paths = self.editors.read(cx).tab_paths();
            self.git_read_bases(paths, cx);
        }
        self.git_rebuild_view(cx);
    }

    /// Builds badges and rows for the newest (status, tree) off the UI thread; one job at a
    /// time, the newest pair wins.
    fn git_rebuild_view(&mut self, cx: &mut Context<Self>) {
        if self.git.view_task.is_some() {
            self.git.view_again = true;
            return;
        }
        let (Some(status), Some(tree), Some(repo)) = (
            self.git.status.clone(),
            self.tree.clone(),
            self.git.repo.clone(),
        ) else {
            return;
        };
        let generation = self.git.generation;
        self.git.view_task = Some(cx.spawn(async move |this, cx| {
            let t0 = std::time::Instant::now();
            let view = cx
                .background_executor()
                .spawn(async move {
                    let prefix = repo.info().project_prefix.clone();
                    let badges = Badges::build(&status, &tree, &prefix);
                    let rows = change_rows(&status, &repo.info().workdir, &prefix);
                    let items = crate::git_ui::changes::items(&rows);
                    let view = GitView {
                        status,
                        badges: Arc::new(badges),
                        rows: Arc::from(rows),
                        items: Arc::from(items),
                    };
                    (view, std::time::Instant::now())
                })
                .await;
            let (view, built) = view;
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            this.update(cx, |this, cx| {
                perf::diag_line(format_args!(
                    "git: view of status {} built in {ms:.2} ms, UI got it {:.2} ms later",
                    view.status.generation,
                    built.elapsed().as_secs_f64() * 1e3
                ));
                this.git_view_built(generation, view, ms, cx)
            })
            .ok();
        }));
    }

    fn git_view_built(&mut self, generation: u64, view: GitView, ms: f64, cx: &mut Context<Self>) {
        self.git.view_task = None;
        if generation != self.git.generation {
            return;
        }
        log::debug!(
            "git: view of {} entries ({} badges) built in {ms:.2} ms",
            view.status.len(),
            view.badges.len()
        );
        let counts = view.status.counts();
        let branch = branch_label(&view.status);
        // Changed paths (a file both staged and modified counts once).
        let dirty = view.status.len();
        self.status
            .update(cx, |s, cx| s.set_git(Some((branch.clone(), dirty)), cx));
        self.file_tree
            .update(cx, |t, cx| t.set_git(Some(view.badges), cx));
        self.git.changes.update(cx, |c, cx| {
            c.set_rows(branch, counts, view.rows, view.items, cx)
        });
        self.git_driver_start(cx);
        if std::mem::take(&mut self.git.view_again) {
            self.git_rebuild_view(cx);
        }
    }

    /// Reads the index version of each path off the UI thread and hands it to its tab.
    pub(super) fn git_read_bases(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(repo) = self.git.repo.clone() else {
            return;
        };
        if paths.is_empty() || self.git.status.is_none() {
            return;
        }
        let generation = self.git.generation;
        cx.spawn(async move |this, cx| {
            let bases = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|p| {
                            let base = match repo.read_base(&p, BaseSide::Index) {
                                Ok(BaseRead::Text(b)) => Some(b),
                                Ok(_) => None,
                                Err(e) => {
                                    log::debug!("git: base of {}: {e}", p.display());
                                    None
                                }
                            };
                            (p, base)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                if generation != this.git.generation {
                    return;
                }
                this.editors.update(cx, |e, cx| {
                    for (p, b) in bases {
                        e.set_git_base(&p, b, cx);
                    }
                })
            })
            .ok();
        })
        .detach();
    }

    /// The project-relative display path.
    pub(super) fn rel_display(&self, path: &Path) -> SharedString {
        let rel = self
            .root
            .as_deref()
            .and_then(|r| path.strip_prefix(r).ok())
            .unwrap_or(path);
        SharedString::from(rel.to_string_lossy().replace('\\', "/"))
    }

    /// Opens the diff of `path` in the editor area: the index against the buffer (or the
    /// file when it is not open), or `HEAD` against the index. `line`: a one-based line of
    /// the new side to scroll to.
    pub(super) fn git_open_diff(
        &mut self,
        path: PathBuf,
        kind: DiffKind,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git.repo.is_none() {
            self.status
                .update(cx, |s, cx| s.notice("Not in a git repository".into(), cx));
            return;
        }
        let rel = self.rel_display(&path);
        let view_kind = match kind {
            DiffKind::Unstaged => Kind::Unstaged,
            DiffKind::Staged => Kind::Staged,
        };
        let view = cx.new(|cx| DiffView::new(path.clone(), rel.clone(), view_kind, cx));
        if let Some(l) = line {
            view.update(cx, |v, cx| v.reveal_line(l as usize, cx));
        }
        self.git_compute_diff(&view, path, kind, cx);
        self.show_diff_view(view, window, cx);
    }

    /// The compare view of an edited file that changed on disk (B-06, G8): the file on disk
    /// against the buffer, with Reload from Disk / Keep Mine.
    pub(super) fn open_compare(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rope) = self.editors.read(cx).rope_of(&path) else {
            return;
        };
        let rel = self.rel_display(&path);
        let view = cx.new(|cx| DiffView::new(path.clone(), rel.clone(), Kind::DiskConflict, cx));
        let weak = view.downgrade();
        let names = (format!("a/{rel}"), format!("b/{rel}"));
        cx.spawn(async move |_, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let mut disk = std::fs::read(&path).map_err(|e| e.to_string())?;
                    if disk.starts_with(b"\xEF\xBB\xBF") {
                        disk.drain(..3);
                    }
                    let d = ide_git::FileDiff::compute_rope(
                        &disk,
                        &rope,
                        ide_git::DiffOptions::default(),
                    );
                    Ok(Computed::from_diff(&d, &names.0, &names.1))
                })
                .await;
            weak.update(cx, |v, cx| v.set_computed(r, cx)).ok();
        })
        .detach();
        self.show_diff_view(view, window, cx);
    }

    pub(super) fn show_diff_view(
        &mut self,
        view: Entity<DiffView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &DiffViewEvent, window, cx| match ev {
                DiffViewEvent::Close => this.close_aux(window, cx),
                DiffViewEvent::Open(p, line) => {
                    let (p, line) = (p.clone(), *line);
                    this.close_aux(window, cx);
                    this.open_file(p, line.map(|l| l.saturating_sub(1)), window, cx);
                }
                DiffViewEvent::Reload(p) => {
                    let p = p.clone();
                    this.close_aux(window, cx);
                    this.editors
                        .update(cx, |e, cx| e.resolve_conflict_for(&p, true, window, cx));
                }
                DiffViewEvent::KeepMine(p) => {
                    let p = p.clone();
                    this.close_aux(window, cx);
                    this.editors
                        .update(cx, |e, cx| e.resolve_conflict_for(&p, false, window, cx));
                }
                DiffViewEvent::Apply {
                    op,
                    path,
                    diff,
                    sel,
                } => this.git_apply_lines(*op, path.clone(), diff.clone(), sel.clone(), window, cx),
            },
        );
        let focus = view.focus_handle(cx);
        self.aux = Some(super::Aux::Diff { view, _sub: sub });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// "Open Changes" for the active file (palette), or a gutter bar's hunk.
    pub(super) fn git_diff_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.editors.read(cx).active().map(|t| t.path.clone()) else {
            self.status
                .update(cx, |s, cx| s.notice("No file is open".into(), cx));
            return;
        };
        self.git_open_diff(path, DiffKind::Unstaged, None, window, cx);
    }

    /// Next / previous change in the active file.
    pub(super) fn git_goto_change(
        &mut self,
        next: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_aux(window, cx);
        let moved = self
            .editors
            .update(cx, |e, cx| e.goto_change(next, window, cx));
        if !moved {
            let msg = if self.git.repo.is_none() {
                "Not in a git repository"
            } else {
                "No changes in this file"
            };
            self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
        }
    }
}

/// The git stat cache: the user cache directory, or under `IRIDIS_DATA_DIR` when that
/// isolates a profile (perf runs, screenshots).
fn stat_cache_dir() -> Option<PathBuf> {
    if std::env::var_os(crate::paths::ENV_DATA_DIR).is_some_and(|v| !v.is_empty()) {
        crate::paths::cache_dir().map(|d| d.join("git"))
    } else {
        ide_git::statcache::default_dir()
    }
}
