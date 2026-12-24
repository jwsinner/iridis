//! Git writes and history on the user's command (C-09b; ADRs 0810–0829): stage, unstage
//! and discard files, hunks and lines; commit and amend; blame; branches; the log and a
//! commit's diff; fetch, pull and push in the TERMINAL.
//!
//! Every operation is an explicit command (an action, a button, a menu item); nothing runs
//! on a timer. Each runs the installed `git` through `ide_git::GitCli` off the UI thread on
//! the app's process supervisor (process group / Job Object, audit log, stopped on cancel or
//! timeout). In an untrusted folder the same commands run with `ide_git::guard`'s overrides:
//! hooks point at an empty folder and the repository's own programs are neutralised, and
//! the commit box says so. One write runs at a time (its Cancel is in CHANGES); reads (blame,
//! log, branches, show) run beside it. After a write the status service re-reads the
//! repository, as it does for a git command run in the terminal (C-09).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use ide_git::refs::{self, RemoteOp};
use ide_git::write::{self, LineSelection};
use ide_git::{
    BaseSide, Branch, Cancel, DiffOptions, ErrorKind, Git, GitCli, GitError, LogEntry, NewSide,
    Repo, RunOptions,
};

use super::Workspace;
use crate::actions;
use crate::design::TypeScale as _;
use crate::diff_view::{Computed, DiffView, HunkOp, Kind};
use crate::git_ui::GitPick;
use crate::git_ui::changes::{DiffKind, Outcome, PathOp, Section};
use crate::picker::{Payload, PickerItem, PickerMode, PickerSource};

/// How many commits Git: Log and File History list.
const LOG_LIMIT: u32 = 500;

/// The git operations' state (part of the workspace's `GitUi`).
#[derive(Default)]
pub(super) struct GitOps {
    /// The write that runs: what it is, and how to stop it.
    busy: Option<(SharedString, Cancel)>,
    /// Blames in flight, by file (a newer request cancels the older).
    blames: Vec<(PathBuf, Cancel)>,
    /// The branch picker's rows.
    branches: Arc<[Branch]>,
    /// The log picker's rows.
    log: Arc<[LogEntry]>,
    /// Create Branch's name field, its error line and the field's subscription.
    name: Option<(
        Entity<InputState>,
        Entity<Option<SharedString>>,
        Subscription,
    )>,
    /// The demo driver ran ([`driver`]).
    driver_started: bool,
}

/// The installed git, found and probed once (`git --version`) on first use, off the UI
/// thread. Not found: every command says how to install it, and the next one looks again.
fn installed_git() -> Result<Git, GitError> {
    static GIT: OnceLock<Git> = OnceLock::new();
    if let Some(g) = GIT.get() {
        return Ok(g.clone());
    }
    let path = std::env::var_os("PATH");
    let g = Git::open(&crate::services::supervisor(), path.as_deref(), &[])?;
    log::info!("git: {} ({})", g.program().display(), g.version());
    Ok(GIT.get_or_init(|| g).clone())
}

/// What a background git job needs from the UI thread.
#[derive(Clone)]
struct Job {
    repo: Repo,
    options: RunOptions,
}

impl Job {
    fn cli(&self) -> Result<GitCli, GitError> {
        Ok(GitCli::new(
            installed_git()?,
            crate::services::supervisor(),
            &self.repo,
            self.options.clone(),
        ))
    }
}

fn rel(repo: &Repo, abs: &Path) -> Result<ide_git::BString, GitError> {
    repo.rel_path(abs)
        .ok_or_else(|| GitError::new("the file is not in the repository's working tree"))
}

fn rels(repo: &Repo, ops: &[PathOp], with_from: bool) -> Vec<ide_git::BString> {
    let mut v: Vec<ide_git::BString> = Vec::with_capacity(ops.len());
    for o in ops {
        if let Some(r) = repo.rel_path(&o.abs) {
            v.push(r);
        }
        if with_from && let Some(r) = o.from_abs.as_deref().and_then(|f| repo.rel_path(f)) {
            v.push(r);
        }
    }
    v
}

/// The file name for messages.
fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// The status bar's wording of a failed command.
fn error_text(e: &GitError) -> SharedString {
    match e.kind() {
        ErrorKind::Cancelled => "Git: cancelled".into(),
        _ => {
            let first = e.message().lines().next().unwrap_or_default();
            format!("Git: {first}").into()
        }
    }
}

/// Byte range of `old` that changes to become `new`, and its replacement: the common
/// prefix and suffix are kept (one small edit, one undo step).
fn minimal_edit(old: &str, new: &str) -> (std::ops::Range<usize>, String) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while pre > 0 && !(old.is_char_boundary(pre) && new.is_char_boundary(pre)) {
        pre -= 1;
    }
    let max = (a.len() - pre).min(b.len() - pre);
    let mut suf = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max)
        .take_while(|(x, y)| x == y)
        .count();
    while suf > 0 && !(old.is_char_boundary(a.len() - suf) && new.is_char_boundary(b.len() - suf)) {
        suf -= 1;
    }
    (pre..a.len() - suf, new[pre..b.len() - suf].to_owned())
}

/// The workspace's git actions.
pub(super) fn on_actions(el: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    use actions::*;
    el.on_action(
        cx.listener(|this, _: &StageHunk, window, cx| this.git_hunk_op(HunkOp::Stage, window, cx)),
    )
    .on_action(cx.listener(|this, _: &UnstageHunk, window, cx| {
        this.git_hunk_op(HunkOp::Unstage, window, cx)
    }))
    .on_action(cx.listener(|this, _: &DiscardHunk, window, cx| {
        this.git_hunk_op(HunkOp::Discard, window, cx)
    }))
    .on_action(
        cx.listener(|this, _: &StageFile, window, cx| this.git_file_op(HunkOp::Stage, window, cx)),
    )
    .on_action(cx.listener(|this, _: &UnstageFile, window, cx| {
        this.git_file_op(HunkOp::Unstage, window, cx)
    }))
    .on_action(cx.listener(|this, _: &DiscardFile, window, cx| {
        this.git_file_op(HunkOp::Discard, window, cx)
    }))
    .on_action(cx.listener(|this, _: &StageAll, window, cx| {
        let t = this.git.changes.read(cx).section_targets(Section::Changes);
        this.git_stage(t, window, cx)
    }))
    .on_action(cx.listener(|this, _: &UnstageAll, window, cx| {
        let t = this.git.changes.read(cx).section_targets(Section::Staged);
        this.git_unstage(t, window, cx)
    }))
    .on_action(cx.listener(|this, _: &GitCommit, window, cx| this.git_commit_command(window, cx)))
    .on_action(cx.listener(|this, _: &GitAmend, window, cx| {
        this.show_nav(super::NavTab::Changes, cx);
        this.git_amend_toggled(true, window, cx);
        this.git
            .changes
            .update(cx, |c, cx| c.focus_message(window, cx));
    }))
    .on_action(cx.listener(|this, _: &GitRemoveStaleLock, window, cx| {
        this.git_remove_stale_lock(window, cx)
    }))
    .on_action(cx.listener(|this, _: &ToggleBlame, window, cx| this.git_toggle_blame(window, cx)))
    .on_action(cx.listener(|this, _: &BlameLine, window, cx| this.git_blame_line(window, cx)))
    .on_action(cx.listener(|this, _: &SwitchBranch, window, cx| this.git_branches(window, cx)))
    .on_action(
        cx.listener(|this, _: &CreateBranch, window, cx| this.git_create_branch_dialog(window, cx)),
    )
    .on_action(
        cx.listener(|this, _: &GitFetch, window, cx| this.git_remote(RemoteOp::Fetch, window, cx)),
    )
    .on_action(
        cx.listener(|this, _: &GitPull, window, cx| this.git_remote(RemoteOp::Pull, window, cx)),
    )
    .on_action(
        cx.listener(|this, _: &GitPush, window, cx| this.git_remote(RemoteOp::Push, window, cx)),
    )
    .on_action(cx.listener(|this, _: &GitLog, window, cx| this.git_log(false, window, cx)))
    .on_action(cx.listener(|this, _: &FileHistory, window, cx| this.git_log(true, window, cx)))
}

impl Workspace {
    fn git_job(&mut self, cx: &mut Context<Self>) -> Option<Job> {
        let Some(repo) = self.git.repo.clone() else {
            self.status
                .update(cx, |s, cx| s.notice("Not in a git repository".into(), cx));
            return None;
        };
        Some(Job {
            repo,
            options: RunOptions {
                trusted: self.trust_ui.trusted,
                no_hooks_dir: crate::paths::data_dir().map(|d| d.join("git").join("no-hooks")),
                env: Vec::new(),
            },
        })
    }

    fn git_notice(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        let msg = msg.into();
        self.status.update(cx, |s, cx| s.notice(msg, cx));
    }

    /// Runs the write `work` off the UI thread (one at a time, cancellable from CHANGES),
    /// then `done` on it and re-reads the repository.
    fn git_write<T: Send + 'static>(
        &mut self,
        what: &'static str,
        work: impl FnOnce(&GitCli, &Repo, &Cancel) -> Result<T, GitError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, GitError>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((running, _)) = &self.git.ops.busy {
            let msg = format!("Git is busy: {running}");
            self.git_notice(msg, cx);
            return;
        }
        let Some(job) = self.git_job(cx) else { return };
        let cancel = Cancel::new();
        let label = SharedString::new_static(what);
        self.git.ops.busy = Some((label.clone(), cancel.clone()));
        self.git
            .changes
            .update(cx, |c, cx| c.set_busy(Some(label), cx));
        let t0 = std::time::Instant::now();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let cli = job.cli()?;
                    work(&cli, &job.repo, &cancel)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                log::info!(
                    "git: {what} {} in {:.0} ms",
                    if r.is_ok() { "done" } else { "failed" },
                    t0.elapsed().as_secs_f64() * 1e3
                );
                this.git.ops.busy = None;
                this.git.changes.update(cx, |c, cx| c.set_busy(None, cx));
                done(this, r, window, cx);
                this.git_refresh(cx);
                this.git_refresh_diff_view(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Runs the read `work` off the UI thread, then `done` on it.
    fn git_read<T: Send + 'static>(
        &mut self,
        cancel: Cancel,
        work: impl FnOnce(&GitCli, &Repo, &Cancel) -> Result<T, GitError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, GitError>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(job) = self.git_job(cx) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let cli = job.cli()?;
                    work(&cli, &job.repo, &cancel)
                })
                .await;
            this.update_in(cx, |this, window, cx| done(this, r, window, cx))
                .ok();
        })
        .detach();
    }

    /// A failed write: the status bar, and CHANGES' outcome line with git's whole message.
    fn git_failed(&mut self, e: &GitError, cx: &mut Context<Self>) {
        log::warn!("git: {e}");
        let text = error_text(e);
        self.git_notice(text.clone(), cx);
        if e.kind() != ErrorKind::Cancelled {
            let detail = (e.message().lines().count() > 1).then(|| e.message().to_owned().into());
            self.git.changes.update(cx, |c, cx| {
                c.set_outcome(
                    Some(Outcome {
                        ok: false,
                        text,
                        detail,
                    }),
                    cx,
                )
            });
        }
    }

    /// CHANGES' Cancel.
    pub(super) fn git_cancel(&mut self) {
        if let Some((_, c)) = &self.git.ops.busy {
            c.cancel();
        }
    }

    // --- Whole files -------------------------------------------------------------------

    /// Stage File / Unstage File / Discard File Changes…: the CHANGES row with focus, else
    /// the active editor's file.
    fn git_file_op(&mut self, op: HunkOp, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .git
            .changes
            .read(cx)
            .focused_target(window, cx)
            .map(|(_, t)| t)
            .or_else(|| {
                let path = self.editors.read(cx).active()?.path.clone();
                let untracked = self
                    .git
                    .changes
                    .read(cx)
                    .section_targets(Section::Changes)
                    .into_iter()
                    .find(|t| t.abs == path)
                    .is_some_and(|t| t.untracked);
                Some(PathOp {
                    abs: path,
                    from_abs: None,
                    untracked,
                })
            });
        let Some(t) = target else {
            self.git_notice("No file is open", cx);
            return;
        };
        match op {
            HunkOp::Stage => self.git_stage(vec![t], window, cx),
            HunkOp::Unstage => self.git_unstage(vec![t], window, cx),
            HunkOp::Discard => self.git_discard_files(vec![t], window, cx),
        }
    }

    pub(super) fn git_stage(
        &mut self,
        ops: Vec<PathOp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ops.is_empty() {
            self.git_notice("Nothing to stage", cx);
            return;
        }
        let n = ops.len();
        let unsaved = ops.iter().any(|o| self.editors.read(cx).tab_dirty(&o.abs));
        self.git_write(
            "Staging…",
            move |cli, repo, cancel| write::stage_paths(cli, &rels(repo, &ops, false), cancel),
            move |this, r, _, cx| match r {
                Ok(()) => {
                    let mut msg = if n == 1 {
                        String::from("Staged 1 file")
                    } else {
                        format!("Staged {n} files")
                    };
                    if unsaved {
                        msg.push_str(" (as saved: unsaved edits are not staged)");
                    }
                    this.git_notice(msg, cx);
                }
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    pub(super) fn git_unstage(
        &mut self,
        ops: Vec<PathOp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ops.is_empty() {
            self.git_notice("Nothing is staged", cx);
            return;
        }
        let n = ops.len();
        self.git_write(
            "Unstaging…",
            move |cli, repo, cancel| {
                write::unstage_paths(cli, repo, &rels(repo, &ops, true), cancel)
            },
            move |this, r, _, cx| match r {
                Ok(()) => this.git_notice(
                    if n == 1 {
                        "Unstaged 1 file".to_owned()
                    } else {
                        format!("Unstaged {n} files")
                    },
                    cx,
                ),
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    /// Discard: asks first (deleting untracked files is said so), then restores tracked
    /// files from the index and deletes untracked ones.
    pub(super) fn git_discard_files(
        &mut self,
        ops: Vec<PathOp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ops.is_empty() {
            return;
        }
        // A folder's files count too: discarding an untracked folder closes them (ADR 1180).
        let dirty = ops.iter().find_map(|o| {
            self.editors
                .read(cx)
                .dirty_tab_under(&o.abs)
                .map(Path::to_path_buf)
        });
        if let Some(p) = dirty {
            let msg = format!(
                "{} has unsaved edits: save or undo them before discarding its changes",
                name_of(&p)
            );
            self.git_notice(msg, cx);
            return;
        }
        let untracked = ops.iter().filter(|o| o.untracked).count();
        let trash = ide_fs::delete::Trash::display_name();
        // Untracked work goes to the trash (VSC-19; ADR 1093); git has the rest.
        let what = match (ops.as_slice(), untracked) {
            ([o], 1) => format!("Move the untracked {} to the {trash}?", name_of(&o.abs)),
            ([o], _) => format!("Discard all changes to {}?", name_of(&o.abs)),
            (_, 0) => format!("Discard the changes to {} files?", ops.len()),
            (_, u) => format!(
                "Discard the changes to {} files and move {u} untracked to the {trash}?",
                ops.len() - u
            ),
        };
        let ops = std::rc::Rc::new(std::cell::RefCell::new(Some(ops)));
        let weak = cx.entity().downgrade();
        self.git_confirm(
            "Discard Changes",
            what,
            "Discard",
            move |window, cx| {
                if let Some(ops) = ops.borrow_mut().take() {
                    weak.update(cx, |this, cx| this.git_run_discard(ops, window, cx))
                        .ok();
                }
            },
            window,
            cx,
        );
    }

    fn git_run_discard(&mut self, ops: Vec<PathOp>, window: &mut Window, cx: &mut Context<Self>) {
        let n = ops.len();
        let trash = self.trash.trash();
        self.git_write(
            "Discarding…",
            move |cli, repo, cancel| {
                let tracked: Vec<PathOp> = ops.iter().filter(|o| !o.untracked).cloned().collect();
                let untracked: Vec<PathOp> = ops.iter().filter(|o| o.untracked).cloned().collect();
                write::discard_paths_to_trash(
                    cli,
                    &rels(repo, &tracked, false),
                    &rels(repo, &untracked, false),
                    &trash,
                    cancel,
                )
            },
            move |this, r, window, cx| match r {
                Ok(out) => this.git_discarded(n, out, window, cx),
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    /// After a Discard: the untracked items in the trash are one Undo (their tabs close and
    /// are kept, as a Move to Trash's are); those that could not go are asked about.
    fn git_discarded(
        &mut self,
        n: usize,
        out: write::TrashedDiscard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut parked = Vec::new();
        for item in &out.trashed {
            let p = self
                .editors
                .update(cx, |e, cx| e.park_under(&item.original, window, cx));
            parked.extend(p);
        }
        let moved = out.trashed.len();
        let msg = if n == 1 && moved == 0 {
            "Discarded the changes to 1 file".to_owned()
        } else if moved == 0 {
            format!("Discarded the changes to {n} files")
        } else if n == moved && moved == 1 {
            super::trash_flow::moved_message(&super::trash_flow::label_of(
                &out.trashed[0].original,
                out.trashed[0].is_dir,
            ))
        } else {
            format!(
                "Discarded the changes to {n} files ({moved} untracked moved to the {})",
                ide_fs::delete::Trash::display_name()
            )
        };
        if moved > 0 {
            let label = if moved == 1 {
                super::trash_flow::label_of(&out.trashed[0].original, out.trashed[0].is_dir)
            } else {
                format!("{moved} untracked items")
            };
            self.push_deleted(out.trashed, parked, label, cx);
            self.status.update(cx, |s, cx| {
                s.notice_with_action(msg.into(), "Undo".into(), cx)
            });
        } else {
            self.git_notice(msg, cx);
        }
        if !out.not_trashed.is_empty() {
            self.git_ask_clean(out.not_trashed, window, cx);
        }
    }

    /// Untracked paths that could not go to the trash: delete them permanently (`git clean`)
    /// only if the user says so.
    fn git_ask_clean(
        &mut self,
        left: Vec<(ide_git::BString, ide_fs::delete::TrashError)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let why = left[0].1.to_string();
        let what = if left.len() == 1 {
            format!(
                "The untracked {} cannot go to the {}: {why}. Delete it permanently? This \
                 cannot be undone.",
                left[0].0,
                ide_fs::delete::Trash::display_name()
            )
        } else {
            format!(
                "{} untracked items cannot go to the {}: {why}. Delete them permanently? This \
                 cannot be undone.",
                left.len(),
                ide_fs::delete::Trash::display_name()
            )
        };
        let paths: Vec<ide_git::BString> = left.into_iter().map(|(p, _)| p).collect();
        let paths = std::rc::Rc::new(std::cell::RefCell::new(Some(paths)));
        let weak = cx.entity().downgrade();
        self.git_confirm(
            "Delete Permanently",
            what,
            "Delete Permanently",
            move |window, cx| {
                if let Some(paths) = paths.borrow_mut().take() {
                    weak.update(cx, |this, cx| {
                        let k = paths.len();
                        this.git_write(
                            "Deleting…",
                            move |cli, _, cancel| write::discard_paths(cli, &[], &paths, cancel),
                            move |this, r, _, cx| match r {
                                Ok(()) => this.git_notice(
                                    format!(
                                        "Deleted {k} untracked item{} permanently",
                                        if k == 1 { "" } else { "s" }
                                    ),
                                    cx,
                                ),
                                Err(e) => this.git_failed(&e, cx),
                            },
                            window,
                            cx,
                        )
                    })
                    .ok();
                }
            },
            window,
            cx,
        );
    }

    /// A confirmation dialog with a danger button.
    fn git_confirm(
        &mut self,
        title: &'static str,
        what: String,
        ok: &'static str,
        on_ok: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_ok = std::rc::Rc::new(on_ok);
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let muted = crate::design::colors(cx).text_muted;
            let on_ok = on_ok.clone();
            dialog
                .title(title)
                .w(crate::design::size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .child(what.clone())
                        .child(div().text_color(muted).child("This cannot be undone.")),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("git-confirm-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("git-confirm-ok").label(ok).danger().on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                on_ok(window, cx);
                            },
                        )),
                )
        });
    }

    // --- Hunks and lines ---------------------------------------------------------------

    /// Stage / Unstage / Discard Hunk: the diff view's selected lines when it shows one,
    /// else the editor's selection or the hunk at its cursor.
    fn git_hunk_op(&mut self, op: HunkOp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(super::Aux::Diff { view, .. }) = &self.aux {
            let view = view.clone();
            if view.update(cx, |v, cx| v.apply_selection(op, cx)) {
                return;
            }
        }
        let Some(tab) = self.editors.read(cx).active() else {
            self.git_notice("No file is open", cx);
            return;
        };
        let path = tab.path.clone();
        let (first, last) = self.editors.read(cx).selected_rows(cx).unwrap_or((1, 1));
        let selection = first != last;
        let rope = self.editors.read(cx).rope_of(&path);
        let dirty = self.editors.read(cx).tab_dirty(&path);
        let Some(job) = self.git_job(cx) else { return };
        let file = path.clone();
        // Find the lines off the UI thread, then run (Discard edits the buffer instead).
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let opts = DiffOptions {
                        context: 0,
                        ..DiffOptions::default()
                    };
                    let new = match (&rope, dirty || op == HunkOp::Discard) {
                        (Some(r), true) => NewSide::Buffer(r),
                        _ => NewSide::Worktree,
                    };
                    let worktree =
                        ide_git::diff_file(&job.repo, &file, BaseSide::Index, new, opts)?;
                    let (diff, first, last) = match op {
                        HunkOp::Stage | HunkOp::Discard => (worktree, first, last),
                        HunkOp::Unstage => {
                            // The editor's lines → the index's, then the staged hunk there.
                            let a = write::old_line_of(&worktree, first);
                            let b = write::old_line_of(&worktree, last);
                            let staged = ide_git::diff_file(
                                &job.repo,
                                &file,
                                BaseSide::Head,
                                NewSide::Index,
                                opts,
                            )?;
                            (staged, a, b)
                        }
                    };
                    let sel = if selection {
                        LineSelection::rows(&diff, first, last)
                    } else {
                        match write::hunk_at_new_line(&diff, first) {
                            Some(h) => LineSelection::hunks(&diff, &[h]),
                            None => LineSelection::new(),
                        }
                    };
                    Ok::<_, GitError>((Arc::new(diff), sel, rope))
                })
                .await;
            this.update_in(cx, |this, window, cx| match found {
                Ok((diff, sel, rope)) if !sel.is_empty() => match op {
                    HunkOp::Discard => {
                        this.git_discard_in_buffer(path, diff, sel, rope, window, cx)
                    }
                    _ => this.git_apply_lines(op, path, diff, sel, window, cx),
                },
                Ok(_) => this.git_notice(
                    match (op, selection) {
                        (HunkOp::Unstage, false) => "No staged change at the cursor",
                        (HunkOp::Unstage, true) => "No staged change in the selection",
                        (_, false) => "No change at the cursor",
                        (_, true) => "No change in the selection",
                    },
                    cx,
                ),
                Err(e) => this.git_failed(&e, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Stage or unstage lines of `diff` (from a diff view or the editor); Discard (diff
    /// view, file on disk) asks first.
    pub(super) fn git_apply_lines(
        &mut self,
        op: HunkOp,
        path: PathBuf,
        diff: Arc<ide_git::FileDiff>,
        sel: LineSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let n = sel.count_in(&diff);
        let lines = if n == 1 {
            "1 line".to_owned()
        } else {
            format!("{n} lines")
        };
        match op {
            HunkOp::Stage => {
                let p = path.clone();
                self.git_write(
                    "Staging lines…",
                    move |cli, repo, cancel| {
                        write::stage_selection(cli, repo, &p, &diff, &sel, cancel)
                    },
                    move |this, r, _, cx| match r {
                        Ok(()) => {
                            this.git_notice(format!("Staged {lines} of {}", name_of(&path)), cx)
                        }
                        Err(e) => this.git_failed(&e, cx),
                    },
                    window,
                    cx,
                )
            }
            HunkOp::Unstage => {
                let p = path.clone();
                self.git_write(
                    "Unstaging lines…",
                    move |cli, repo, cancel| {
                        write::unstage_selection(cli, repo, &p, &diff, &sel, cancel)
                    },
                    move |this, r, _, cx| match r {
                        Ok(()) => {
                            this.git_notice(format!("Unstaged {lines} of {}", name_of(&path)), cx)
                        }
                        Err(e) => this.git_failed(&e, cx),
                    },
                    window,
                    cx,
                )
            }
            HunkOp::Discard => {
                if self.editors.read(cx).tab_dirty(&path) {
                    let rope = self.editors.read(cx).rope_of(&path);
                    self.git_discard_in_buffer(path, diff, sel, rope, window, cx);
                    return;
                }
                let what = format!("Discard {lines} of {}?", name_of(&path));
                let weak = cx.entity().downgrade();
                let args = std::rc::Rc::new(std::cell::RefCell::new(Some((path, diff, sel))));
                self.git_confirm(
                    "Discard Lines",
                    what,
                    "Discard",
                    move |window, cx| {
                        let Some((path, diff, sel)) = args.borrow_mut().take() else {
                            return;
                        };
                        let lines = lines.clone();
                        weak.update(cx, |this, cx| {
                            let p = path.clone();
                            this.git_write(
                                "Discarding lines…",
                                move |_, repo, _| write::discard_selection(repo, &p, &diff, &sel),
                                move |this, r, _, cx| match r {
                                    Ok(()) => this.git_notice(
                                        format!("Discarded {lines} of {}", name_of(&path)),
                                        cx,
                                    ),
                                    Err(e) => this.git_failed(&e, cx),
                                },
                                window,
                                cx,
                            )
                        })
                        .ok();
                    },
                    window,
                    cx,
                );
            }
        }
    }

    /// Discard Hunk in the editor: undoes the change in the buffer (one undo step; saving
    /// writes it), after asking.
    fn git_discard_in_buffer(
        &mut self,
        path: PathBuf,
        diff: Arc<ide_git::FileDiff>,
        sel: LineSelection,
        rope: Option<ide_doc::Rope>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rope) = rope else {
            // Not open: the diff view's discard (the file on disk).
            self.git_apply_lines(HunkOp::Discard, path, diff, sel, window, cx);
            return;
        };
        let n = sel.count_in(&diff);
        let what = format!(
            "Discard {} in {}? The editor gets the staged text back; Undo restores it.",
            if n == 1 {
                "1 changed line".to_owned()
            } else {
                format!("{n} changed lines")
            },
            name_of(&path)
        );
        let weak = cx.entity().downgrade();
        let args = std::rc::Rc::new(std::cell::RefCell::new(Some((path, diff, sel, rope))));
        self.git_confirm(
            "Discard Hunk",
            what,
            "Discard",
            move |window, cx| {
                let Some((path, diff, sel, rope)) = args.borrow_mut().take() else {
                    return;
                };
                let current = rope.to_string();
                let merged = write::merge(&diff, &sel, true);
                // The diff is in checkout form; the buffer keeps its own line endings.
                let merged = if diff.new_text() == current.as_bytes() {
                    merged
                } else {
                    write::same_endings_as(&merged, current.as_bytes()).unwrap_or(merged)
                };
                let Ok(merged) = String::from_utf8(merged) else {
                    return;
                };
                let (range, text) = minimal_edit(&current, &merged);
                weak.update(cx, |this, cx| {
                    let ok = this.editors.update(cx, |e, cx| {
                        e.replace_in(&path, &rope, range, &text, window, cx)
                    });
                    if !ok {
                        this.git_notice("The file changed meanwhile: try again", cx);
                    }
                })
                .ok();
            },
            window,
            cx,
        );
    }

    /// After a write: a git diff view in the editor area is computed again in place.
    fn git_refresh_diff_view(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(super::Aux::Diff { view, .. }) = &self.aux else {
            return;
        };
        let view = view.clone();
        let (kind, path, top) = {
            let v = view.read(cx);
            (v.kind().clone(), v.path().to_path_buf(), v.top_line(cx))
        };
        let kind = match kind {
            Kind::Unstaged => DiffKind::Unstaged,
            Kind::Staged => DiffKind::Staged,
            _ => return,
        };
        if let Some(l) = top {
            view.update(cx, |v, cx| v.reveal_line(l, cx));
        }
        self.git_compute_diff(&view, path, kind, cx);
    }

    /// Computes the git diff of `path` into `view` off the UI thread.
    pub(super) fn git_compute_diff(
        &mut self,
        view: &Entity<DiffView>,
        path: PathBuf,
        kind: DiffKind,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.repo.clone() else {
            return;
        };
        let rel = self.rel_display(&path);
        // The buffer only when it has unsaved edits: a saved file diffs as on disk, so
        // discarding lines from the view can check the file it rewrites.
        let rope = match kind {
            DiffKind::Unstaged if self.editors.read(cx).tab_dirty(&path) => {
                self.editors.read(cx).rope_of(&path)
            }
            _ => None,
        };
        let weak = view.downgrade();
        let names = (format!("a/{rel}"), format!("b/{rel}"));
        cx.spawn(async move |_, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let (old, new) = match kind {
                        DiffKind::Unstaged => (
                            BaseSide::Index,
                            match &rope {
                                Some(r) => NewSide::Buffer(r),
                                None => NewSide::Worktree,
                            },
                        ),
                        DiffKind::Staged => (BaseSide::Head, NewSide::Index),
                    };
                    ide_git::diff_file(&repo, &path, old, new, DiffOptions::default())
                        .map(|d| Computed::from_git_diff(d, &names.0, &names.1))
                        .map_err(|e| e.to_string())
                })
                .await;
            weak.update(cx, |v, cx| v.set_computed(r, cx)).ok();
        })
        .detach();
    }

    // --- Commit ------------------------------------------------------------------------

    /// Git: Commit: CHANGES with the message focused, or the commit when it has a message.
    fn git_commit_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_nav(super::NavTab::Changes, cx);
        let has = !self.git.changes.read(cx).message_text(cx).trim().is_empty();
        self.git.changes.update(cx, |c, cx| {
            if has {
                c.submit(cx)
            } else {
                c.focus_message(window, cx)
            }
        });
    }

    /// Git: Remove Stale Index Lock (JB-18, ADR 1124): removes `index.lock` only when no git
    /// runs on the machine and the lock is not new; otherwise says why it was kept.
    fn git_remove_stale_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git_write(
            "Removing the stale lock",
            |_, repo, _| ide_git::remove_stale_index_lock(&repo.info().git_dir),
            |this, r, _, cx| match r {
                Ok(Some(p)) => {
                    log::info!("git: removed the stale lock {}", p.display());
                    this.git_notice("Git: removed the stale index.lock", cx);
                    this.git.changes.update(cx, |c, cx| c.set_outcome(None, cx));
                }
                Ok(None) => this.git_notice("Git: the repository is not locked", cx),
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    /// Amend ticked: fill in the last commit's message (read off the UI thread).
    pub(super) fn git_amend_toggled(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !on {
            self.git
                .changes
                .update(cx, |c, cx| c.set_amend(false, None, window, cx));
            return;
        }
        let Some(repo) = self.git.repo.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let last = cx
                .background_executor()
                .spawn(async move { repo.head_message() })
                .await;
            this.update_in(cx, |this, window, cx| {
                if last.is_none() {
                    this.git_notice("There is no commit to amend yet", cx);
                }
                let on = last.is_some();
                this.git
                    .changes
                    .update(cx, |c, cx| c.set_amend(on, last, window, cx));
            })
            .ok();
        })
        .detach();
    }

    /// Commit (or amend) with `message`: `git commit -F -` with the user's own hooks and
    /// signing when trusted; untrusted, hooks are skipped and the outcome says which.
    pub(super) fn git_commit(
        &mut self,
        message: String,
        amend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.git_write(
            if amend {
                "Amending…"
            } else {
                "Committing…"
            },
            {
                let message = message.clone();
                move |cli, _, cancel| {
                    let mut req = ide_git::CommitRequest::new(&message);
                    req.amend = amend;
                    ide_git::commit::commit(cli, &req, cancel)
                }
            },
            move |this, r, window, cx| match r {
                Ok(c) => {
                    let short = &c.id[..c.id.len().min(7)];
                    let mut text = format!(
                        "{} {short}: {}",
                        if amend { "Amended" } else { "Committed" },
                        c.summary
                    );
                    if !c.skipped_hooks.is_empty() {
                        text.push_str(" · untrusted folder, hooks not run: ");
                        text.push_str(&c.skipped_hooks.join(", "));
                    }
                    let detail =
                        (!c.output.trim().is_empty()).then(|| c.output.trim().to_owned().into());
                    this.git_notice(text.clone(), cx);
                    this.git.changes.update(cx, |p, cx| {
                        p.committed(&message, window, cx);
                        p.set_outcome(
                            Some(Outcome {
                                ok: true,
                                text: text.into(),
                                detail,
                            }),
                            cx,
                        );
                    });
                    this.git_reblame_all(window, cx);
                }
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    // --- Blame -------------------------------------------------------------------------

    /// Git: Toggle Blame for the active file.
    fn git_toggle_blame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.editors.read(cx).active().map(|t| t.path.clone()) else {
            self.git_notice("No file is open", cx);
            return;
        };
        if self.editors.read(cx).blame_shown(&path) {
            self.editors.update(cx, |e, cx| e.clear_blame(&path, cx));
            return;
        }
        self.git_notice("Blaming…", cx);
        self.git_blame(path, true, window, cx);
    }

    /// Saved: a blamed file is blamed again (its edited lines were "not committed").
    pub(super) fn git_blame_saved(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editors.read(cx).blame_shown(path) {
            self.git_blame(path.to_path_buf(), false, window, cx);
        }
    }

    /// After a commit: every blamed file again.
    fn git_reblame_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for p in self.editors.read(cx).blamed_paths() {
            self.git_blame(p, false, window, cx);
        }
    }

    /// Blames the open file `path` (its buffer when it has unsaved edits) and shows it.
    fn git_blame(
        &mut self,
        path: PathBuf,
        first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((rope, version)) = self.editors.read(cx).blame_input(&path) else {
            return;
        };
        let Some(repo) = self.git.repo.clone() else {
            self.git_notice("Not in a git repository", cx);
            return;
        };
        let Ok(rel) = rel(&repo, &path) else {
            self.git_notice("The file is not in the repository", cx);
            return;
        };
        let cancel = Cancel::new();
        if let Some(i) = self.git.ops.blames.iter().position(|(p, _)| *p == path) {
            self.git.ops.blames.swap_remove(i).1.cancel();
        }
        self.git.ops.blames.push((path.clone(), cancel.clone()));
        let t0 = std::time::Instant::now();
        let p = path.clone();
        self.git_read(
            cancel,
            move |cli, _, cancel| {
                let bytes = rope.map(|r| r.to_string().into_bytes());
                let b = ide_git::blame::blame(cli, rel.as_ref(), bytes.as_deref(), cancel)?;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                let labels: Arc<[_]> = crate::git_ui::blame::labels(&b, now).into();
                Ok((Arc::new(b), labels))
            },
            move |this, r, window, cx| {
                this.git.ops.blames.retain(|(q, _)| *q != p);
                match r {
                    Ok((b, labels)) => {
                        let lines = b.lines.len();
                        log::info!(
                            "git: blame of {} ({lines} lines) in {:.0} ms",
                            name_of(&p),
                            t0.elapsed().as_secs_f64() * 1e3
                        );
                        let installed = this
                            .editors
                            .update(cx, |e, cx| e.set_blame(&p, version, b, labels, cx));
                        if !installed {
                            this.git_blame(p, first, window, cx);
                        } else if first {
                            // Replaces "Blaming…".
                            this.git_notice("Blame shown: click an annotation for its commit", cx);
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::Cancelled => {}
                    Err(e) => {
                        if first {
                            this.git_failed(&e, cx);
                        } else {
                            log::warn!("git: blame of {}: {e}", name_of(&p));
                        }
                    }
                }
            },
            window,
            cx,
        );
    }

    /// Git: Blame Line: the commit that last changed the cursor's line, in the commit view.
    fn git_blame_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, line)) = self.editors.read(cx).cursor_line(cx) else {
            self.git_notice("No file is open", cx);
            return;
        };
        let row = line.saturating_sub(1) as usize;
        if let Some(c) = self.editors.read(cx).blame_commit_at(&path, row) {
            self.git_show_line_commit(c, line, path, window, cx);
            return;
        }
        let Some((rope, _)) = self.editors.read(cx).blame_input(&path) else {
            return;
        };
        let Some(repo) = self.git.repo.clone() else {
            self.git_notice("Not in a git repository", cx);
            return;
        };
        let Ok(rel) = rel(&repo, &path) else {
            self.git_notice("The file is not in the repository", cx);
            return;
        };
        self.git_read(
            Cancel::new(),
            move |cli, _, cancel| {
                let bytes = rope.map(|r| r.to_string().into_bytes());
                let b = ide_git::blame::blame(cli, rel.as_ref(), bytes.as_deref(), cancel)?;
                Ok(b.commit_of(row).cloned())
            },
            move |this, r, window, cx| match r {
                Ok(Some(c)) => this.git_show_line_commit(c, line, path, window, cx),
                Ok(None) => this.git_notice("This line has no blame", cx),
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    fn git_show_line_commit(
        &mut self,
        c: ide_git::BlameCommit,
        line: u32,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if c.is_uncommitted() {
            self.git_notice(format!("Line {line} is not committed yet"), cx);
            return;
        }
        self.git_show_commit(c.id, Some(path), window, cx);
    }

    /// The commit view of `id` (a full id), scrolled to `path`'s file when given.
    pub(super) fn git_show_commit(
        &mut self,
        id: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.repo.clone() else {
            self.git_notice("Not in a git repository", cx);
            return;
        };
        let file = path.as_deref().and_then(|p| repo.rel_path(p));
        let view = cx.new(|cx| {
            DiffView::new(
                path.clone().unwrap_or_default(),
                SharedString::default(),
                Kind::Commit(id.clone()),
                cx,
            )
        });
        if let Some(f) = file {
            let f = SharedString::from(f.to_string());
            view.update(cx, |v, cx| v.reveal_file(f, cx));
        }
        let weak = view.downgrade();
        self.git_read(
            Cancel::new(),
            move |cli, _, cancel| {
                let d = refs::show(cli, &id, cancel)?;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                Ok(Computed::from_commit(&d, now))
            },
            move |_, r, _, cx| {
                weak.update(cx, |v, cx| v.set_computed(r.map_err(|e| e.to_string()), cx))
                    .ok();
            },
            window,
            cx,
        );
        self.show_diff_view(view, window, cx);
    }

    // --- Branches ----------------------------------------------------------------------

    /// Git: Switch Branch…: local branches (ahead/behind their upstream), then remote ones.
    fn git_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git_read(
            Cancel::new(),
            |cli, _, cancel| refs::branches(cli, cancel),
            |this, r, window, cx| match r {
                Ok(b) => this.git_show_branches(b, window, cx),
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    fn git_show_branches(
        &mut self,
        branches: Vec<Branch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let mut items: Vec<PickerItem> = Vec::with_capacity(branches.len() + 1);
        items.push(PickerItem {
            label_start: 0,
            label: "Create Branch…".into(),
            detail: "from the current commit, and switch to it".into(),
            right: SharedString::default(),
            badge: "+",
            payload: Payload::Git(GitPick::CreateBranch),
            disabled: None,
        });
        for (i, b) in branches.iter().enumerate() {
            let mut detail = String::new();
            if b.ahead > 0 {
                detail.push_str(&format!("↑{} ", b.ahead));
            }
            if b.behind > 0 {
                detail.push_str(&format!("↓{} ", b.behind));
            }
            if b.ahead > 0 || b.behind > 0 {
                detail.push_str("· ");
            }
            if let Some(u) = &b.upstream {
                detail.push_str(u);
                if b.gone {
                    detail.push_str(" (gone)");
                }
                detail.push_str(" · ");
            }
            detail.push_str(&b.subject);
            items.push(PickerItem {
                label_start: 0,
                label: b.name.clone().into(),
                detail: detail.into(),
                right: if b.current {
                    SharedString::default()
                } else {
                    crate::git_ui::blame::ago(b.time, now).into()
                },
                // Every row has a badge so the names line up: a check for the current branch.
                badge: if b.current { "✓" } else { " " },
                payload: Payload::Git(GitPick::Branch(i as u32)),
                disabled: b.current.then(|| "current branch".into()),
            });
        }
        self.git.ops.branches = branches.into();
        let aliases = vec![""; items.len()];
        self.show_picker(
            PickerMode::Branches,
            PickerSource::Palette(items.into(), aliases),
            window,
            cx,
        );
    }

    /// A git picker row was chosen.
    pub(super) fn git_pick(&mut self, pick: GitPick, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            GitPick::CreateBranch => self.git_create_branch_dialog(window, cx),
            GitPick::Branch(i) => {
                let Some(b) = self.git.ops.branches.get(i as usize).cloned() else {
                    return;
                };
                let name = b.name.clone();
                self.git_write(
                    "Switching branch…",
                    move |cli, _, cancel| refs::switch(cli, &b.name, b.remote, cancel),
                    move |this, r, _, cx| match r {
                        Ok(()) => this.git_notice(format!("Switched to {name}"), cx),
                        Err(e) => this.git_failed(&e, cx),
                    },
                    window,
                    cx,
                );
            }
            GitPick::Commit(i) => {
                if let Some(e) = self.git.ops.log.get(i as usize) {
                    let id = e.id.clone();
                    let path = self.editors.read(cx).active().map(|t| t.path.clone());
                    self.git_show_commit(id, path, window, cx);
                }
            }
        }
    }

    /// Git: Create Branch…: a name (checked with `git check-ref-format`), then
    /// `git switch -c`.
    fn git_create_branch_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_job(cx).is_none() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("feature/my-change"));
        let error: Entity<Option<SharedString>> = cx.new(|_| None);
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.git_create_branch(window, cx);
            }
        });
        self.git.ops.name = Some((input.clone(), error.clone(), sub));
        let weak = cx.entity().downgrade();
        let focus = input.clone();
        let err = error.clone();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let muted = crate::design::colors(cx).text_muted;
            let danger = crate::design::colors(cx).danger;
            let weak = weak.clone();
            dialog
                .title("Create Branch")
                .w(crate::design::size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .child(
                            div().text_color(muted).child(
                                "A new branch at the current commit; Iridis switches to it.",
                            ),
                        )
                        .child(Input::new(&input))
                        .children(
                            err.read(cx)
                                .clone()
                                .map(|e| div().text_color(danger).child(e)),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("branch-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("branch-ok").label("Create").primary().on_click(
                            move |_, window, cx| {
                                weak.update(cx, |this, cx| this.git_create_branch(window, cx))
                                    .ok();
                            },
                        )),
                )
        });
        focus.update(cx, |s, cx| s.focus(window, cx));
    }

    fn git_create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, error, _)) = &self.git.ops.name else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let error = Some(error.clone());
        let shown = name.clone();
        self.git_write(
            "Creating branch…",
            move |cli, _, cancel| {
                refs::check_branch_name(cli, &name, cancel)?;
                refs::create_branch(cli, &name, true, cancel)
            },
            move |this, r, window, cx| match r {
                Ok(()) => {
                    window.close_dialog(cx);
                    this.git.ops.name = None;
                    this.git_notice(format!("Created and switched to {shown}"), cx);
                }
                Err(e) => {
                    if let Some(err) = &error {
                        let msg: SharedString = e
                            .message()
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned()
                            .into();
                        err.update(cx, |v, cx| {
                            *v = Some(msg);
                            cx.notify();
                        });
                    } else {
                        this.git_failed(&e, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    // --- Log ---------------------------------------------------------------------------

    /// Git: Log (`file: false`) or File History of the active file (renames followed).
    fn git_log(&mut self, file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let path = if file {
            match self.editors.read(cx).active().map(|t| t.path.clone()) {
                Some(p) => Some(p),
                None => {
                    self.git_notice("No file is open", cx);
                    return;
                }
            }
        } else {
            None
        };
        let Some(repo) = self.git.repo.clone() else {
            self.git_notice("Not in a git repository", cx);
            return;
        };
        let rel = match &path {
            Some(p) => match rel(&repo, p) {
                Ok(r) => Some(r),
                Err(e) => {
                    self.git_failed(&e, cx);
                    return;
                }
            },
            None => None,
        };
        self.git_read(
            Cancel::new(),
            move |cli, _, cancel| {
                refs::log(cli, rel.as_ref().map(|r| r.as_ref()), LOG_LIMIT, cancel)
            },
            move |this, r, window, cx| match r {
                Ok(entries) if entries.is_empty() => this.git_notice("No commits yet", cx),
                Ok(entries) => this.git_show_log(entries, window, cx),
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }

    fn git_show_log(
        &mut self,
        entries: Vec<LogEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let items: Vec<PickerItem> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| PickerItem {
                label_start: 0,
                label: e.subject.clone().into(),
                detail: format!("{} · {}", &e.id[..e.id.len().min(7)], e.author).into(),
                right: crate::git_ui::blame::ago(e.time, now).into(),
                badge: "",
                payload: Payload::Git(GitPick::Commit(i as u32)),
                disabled: None,
            })
            .collect();
        // The palette matcher looks at titles and aliases: the id and author match too.
        let aliases: Vec<&'static str> = vec![""; items.len()];
        self.git.ops.log = entries.into();
        self.show_picker(
            PickerMode::GitLog,
            PickerSource::Palette(items.into(), aliases),
            window,
            cx,
        );
    }

    // --- Remotes -----------------------------------------------------------------------

    /// Git: Fetch / Pull / Push in a TERMINAL tab: git's own output, and its own credential
    /// helpers and prompts (Iridis stores no credentials).
    fn git_remote(&mut self, op: RemoteOp, window: &mut Window, cx: &mut Context<Self>) {
        // A branch without an upstream gets one on push (the only remote).
        let branch = self.git.status.as_ref().and_then(|s| match &s.head {
            ide_git::Head::Branch { name, .. } if s.upstream.is_none() => Some(name.clone()),
            _ => None,
        });
        let untrusted = !self.trust_ui.trusted;
        let title: SharedString = match op {
            RemoteOp::Fetch => "git fetch".into(),
            RemoteOp::Pull => "git pull".into(),
            RemoteOp::Push => "git push".into(),
        };
        self.git_read(
            Cancel::new(),
            move |cli, _, cancel| {
                let remotes = refs::remotes(cli, cancel)?;
                if remotes.is_empty() {
                    return Err(GitError::new("this repository has no remote"));
                }
                let args = refs::remote_args(op, branch.as_deref(), &remotes);
                let os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
                cli.terminal_spec(&os, cancel)
            },
            move |this, r, window, cx| match r {
                Ok(spec) => {
                    this.lsp_ui.bottom = Some(super::lsp_ui::Bottom::Terminal);
                    this.terminal
                        .panel
                        .update(cx, |p, cx| p.run_git(spec, title, untrusted, cx));
                    let f = this.terminal.panel.read(cx).focus_target(cx);
                    window.focus(&f, cx);
                    cx.notify();
                }
                Err(e) => this.git_failed(&e, cx),
            },
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::minimal_edit;

    #[test]
    fn the_buffer_edit_is_the_changed_middle() {
        assert_eq!(
            minimal_edit("a\nB\nc\n", "a\nb\nc\n"),
            (2..3, "b".to_owned())
        );
        assert_eq!(
            minimal_edit("a\nc\n", "a\nb\nc\n"),
            (2..2, "b\n".to_owned())
        );
        assert_eq!(minimal_edit("a\nb\nc\n", "a\nc\n"), (2..4, String::new()));
        assert_eq!(minimal_edit("same", "same"), (4..4, String::new()));
        // Never inside a character.
        let (r, t) = minimal_edit("aé", "aè");
        assert_eq!((r, t.as_str()), (1..3, "è"));
    }
}

/// `IRIDIS_PERF_GIT`: the git views' demo driver (C-09b screenshots). After the first status
/// is shown, by mode:
///
/// - `changes`: CHANGES with `IRIDIS_PERF_GIT_MESSAGE` in the commit box, and the diff of
///   `IRIDIS_PERF_GIT_FILE` (default `lib/shop/cart.ex`) with its hunk markers.
/// - `blame`: the file with its blame gutter.
/// - `branches`: the branch picker.
/// - `commit`: the commit view of `HEAD`, at the file.
///
/// Each mode logs `perf: git: shot <mode>` when the window shows it (the screenshot script
/// waits for that line). The driver never quits; its container does.
pub(super) mod driver {
    use std::sync::OnceLock;

    /// The mode from `IRIDIS_PERF_GIT` (read once).
    pub fn mode() -> Option<&'static str> {
        static M: OnceLock<Option<&'static str>> = OnceLock::new();
        *M.get_or_init(|| {
            let v = std::env::var("IRIDIS_PERF_GIT").ok()?;
            ["changes", "blame", "branches", "commit"]
                .into_iter()
                .find(|m| *m == v)
        })
    }

    pub fn var(name: &str, default: &str) -> String {
        std::env::var(name)
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| default.to_owned())
    }
}

impl Workspace {
    /// The first status was shown: start the demo driver once (see [`driver`]).
    pub(super) fn git_driver_start(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = driver::mode() else { return };
        if std::mem::replace(&mut self.git.ops.driver_started, true) {
            return;
        }
        let handle = self.window;
        log::info!("perf: git: driver {mode}");
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(800))
                .await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| this.git_drive(mode, window, cx))
                    .ok();
            })
            .ok();
            // Long enough for the diff's highlighting, the blame and the picker's git read.
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2500))
                .await;
            let shown = cx
                .update_window(handle, |_, window, cx| {
                    window.refresh();
                    this.update(cx, |this, cx| match mode {
                        "blame" => this
                            .editors
                            .read(cx)
                            .active()
                            .is_some_and(|t| this.editors.read(cx).blame_shown(&t.path)),
                        _ => true,
                    })
                    .unwrap_or(false)
                })
                .unwrap_or(false);
            log::info!(
                "perf: git: shot {mode}{}",
                if shown { "" } else { " (not shown)" }
            );
        })
        .detach();
    }

    fn git_drive(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let file = root.join(driver::var("IRIDIS_PERF_GIT_FILE", "lib/shop/cart.ex"));
        match mode {
            "changes" => {
                self.show_nav(super::NavTab::Changes, cx);
                let msg = driver::var(
                    "IRIDIS_PERF_GIT_MESSAGE",
                    "Total the cart with discounts\n\nApply the line discounts before tax.",
                );
                self.git
                    .changes
                    .update(cx, |c, cx| c.set_message_text(msg, window, cx));
                self.git_open_diff(file, DiffKind::Unstaged, None, window, cx);
            }
            "blame" => {
                self.open_file(file.clone(), None, window, cx);
                cx.spawn_in(window, async move |this, cx| {
                    for _ in 0..50 {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(100))
                            .await;
                        let open = this
                            .update(cx, |this, cx| {
                                this.editors
                                    .read(cx)
                                    .active()
                                    .is_some_and(|t| t.path == file)
                            })
                            .unwrap_or(false);
                        if open {
                            break;
                        }
                    }
                    this.update_in(cx, |this, window, cx| this.git_toggle_blame(window, cx))
                        .ok();
                })
                .detach();
            }
            "branches" => self.git_branches(window, cx),
            "commit" => self.git_show_commit("HEAD".to_owned(), Some(file), window, cx),
            _ => {}
        }
    }
}
