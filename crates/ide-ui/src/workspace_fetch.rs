//! Dependency fetch and rollback in the window (C-13 GUI: the checklist at the end of
//! `crates/ide-hex/README.md`; ADRs 0312–0313 for the core, 0402 for this part).
//!
//! Confirm in the package view (trusted only) runs one `ide_hex::fetch::DepTransaction`:
//!
//! - **Closed `mix.exs`:** on a worker, `begin` (the snapshot, before anything is
//!   written), `apply` (the planner's atomic write), `fetch` (a user `mix deps.get` through
//!   the job queue).
//! - **Open `mix.exs`:** if it has unsaved edits it is saved first, so the snapshot is the
//!   text the user sees; then `begin` on a worker, the plan applied in the editor as one
//!   undo step, saved after the edit syncs (next effect cycle), and `edited` with the stamp
//!   of the bytes that save wrote; then `fetch` on a worker.
//!
//! A plan whose text changed (`Conflict::Changed`, or `plan.check` in the editor) goes back
//! to the preview: nothing has run. Once the job is in the queue the package view gives way
//! to the fetch panel (`hex_ui::fetch`), which follows the queue's events for the job and
//! its output (a 200 ms ticker while it runs). `JobEvent::Finished` moves the `FetchJob` to
//! a worker, where `finish` reads the lock and lists the downloads, and the diffs are made;
//! the panel then shows the outcome. On success the workspace re-probes, tells Expert that
//! `mix.exs` and `mix.lock` changed and reloads PACKAGES; it never compiles. On failure or
//! cancel the rollback offer keeps the core's `Rollback` behind a mutex: Restore and the
//! watcher-driven refresh run on a worker, and nothing writes `mix.exs` or `mix.lock` but
//! a Restore click (G15).
//!
//! Remove Dependency (C-15, ADR 0443) is the same transaction with the removal plan and
//! `mix deps.unlock --unused` ([`DepOp::Remove`]); when the user ticked "also delete",
//! a successful unlock is followed by `mix deps.clean <app>` as its own user job.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::*;
use ide_hex::fetch::{
    DepFile, DepTransaction, FetchJob, FetchOutcome, LockChange, RestoreError, Rollback,
    RollbackState, Stamp,
};
use ide_hex::planner::{Conflict, EditPlan, MixCommand};
use ide_mix::jobs::{JobEvent, JobHandle, JobState, Outcome};
use ide_mix::project::ProjectModel;
use ide_mix::{Toolchain, TrustedProject};

use super::{Aux, Workspace};
use crate::hex_ui::detail::{PackageView, PreviewState};
use crate::hex_ui::fetch::{
    CleanState, FetchEvent, FetchKind, FetchPanel, InstalledRow, OutcomeData, OutcomeKind,
    RollbackRow, RowState,
};
use crate::hex_ui::remove::{RemoveState, RemoveView};
use crate::services::job_queue;

/// The output ticker's period while a fetch runs.
const TICK: Duration = Duration::from_millis(200);

/// The window's dependency-fetch state.
#[derive(Default)]
pub(super) struct FetchUi {
    /// The last fetch's panel, kept until the next add or another folder.
    panel: Option<(Entity<FetchPanel>, Subscription)>,
    /// The running fetch (moved to a worker when it finishes).
    job: Option<FetchJob>,
    /// Its queue handle (output, cancel), kept after `job` moves.
    handle: Option<JobHandle>,
    /// An add waiting for a save of the open `mix.exs`.
    pending: Option<Pending>,
    /// The offer of the last failed or cancelled fetch.
    rollback: Option<Arc<Mutex<Rollback>>>,
    /// `mix.exs` and `mix.lock` of the last transaction (refresh triggers).
    files: Vec<PathBuf>,
    ticker: Option<Task<()>>,
    /// Bytes of output already shown.
    shown: usize,
    /// The last transaction's operation (the clean step after a removal).
    op: Option<DepOp>,
    /// Its command as shown ("mix deps.get").
    command: String,
}

/// What a dependency transaction does around the `mix.exs` edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DepOp {
    /// Add Dependency: `mix deps.get` after the insertion.
    Add,
    /// Remove Dependency (C-15): `mix deps.unlock --unused` after the deletion, then
    /// `mix deps.clean <app>` when `clean`.
    Remove {
        /// The dependency's app name.
        app: String,
        /// "Also delete deps/<app>".
        clean: bool,
    },
}

impl DepOp {
    fn command(&self, model: &ProjectModel) -> MixCommand {
        match self {
            DepOp::Add => ide_hex::planner::mix_command(model),
            DepOp::Remove { .. } => ide_hex::planner::unlock_command(model),
        }
    }
}

/// The view that asked for the transaction (it shows the steps before the fetch panel).
#[derive(Clone)]
pub(super) enum Asker {
    /// The package view's Add Dependency.
    Add(WeakEntity<PackageView>),
    /// The remove view's Remove Dependency.
    Remove(WeakEntity<RemoveView>),
}

impl Asker {
    fn applying(&self, msg: impl Into<SharedString>, cx: &mut App) {
        let msg = msg.into();
        match self {
            Asker::Add(v) => v
                .update(cx, |v, cx| v.set_preview(PreviewState::Applying(msg), cx))
                .ok(),
            Asker::Remove(v) => v.update(cx, |v, cx| v.set_applying(msg, cx)).ok(),
        };
    }

    fn failed(&self, msg: impl Into<SharedString>, cx: &mut App) {
        let msg = msg.into();
        match self {
            Asker::Add(v) => v
                .update(cx, |v, cx| v.set_preview(PreviewState::Failed(msg), cx))
                .ok(),
            Asker::Remove(v) => v
                .update(cx, |v, cx| v.set_state(RemoveState::Failed(msg), cx))
                .ok(),
        };
    }

    /// Still waiting for this transaction (not cancelled in the view).
    fn is_applying(&self, cx: &App) -> bool {
        match self {
            Asker::Add(v) => v.upgrade().is_some_and(|v| v.read(cx).is_applying()),
            Asker::Remove(v) => v.upgrade().is_some_and(|v| v.read(cx).is_applying()),
        }
    }
}

/// A confirmed add on an open `mix.exs`, between its saves.
struct Pending {
    path: PathBuf,
    plan: Arc<EditPlan>,
    view: Asker,
    op: DepOp,
    model: Arc<ProjectModel>,
    token: TrustedProject,
    toolchain: Arc<Toolchain>,
    /// `None`: saving the user's own edits before the snapshot; `Some`: the edit is in,
    /// saving it.
    tx: Option<DepTransaction>,
}

/// Why an add stopped before its fetch started.
enum Stop {
    /// The text changed since the preview: plan again.
    Replan,
    /// Shown in the preview.
    Failed(String),
}

impl Workspace {
    /// Confirm (trusted; checked by the caller): snapshot, edit, fetch (module docs).
    pub(super) fn fetch_confirm(
        &mut self,
        view: Asker,
        path: PathBuf,
        plan: Arc<EditPlan>,
        op: DepOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fail = |view: &Asker, msg: String, cx: &mut Context<Self>| view.failed(msg, cx);
        let (token, toolchain) = match self.services.read(cx).mix_context() {
            Ok(c) => c,
            Err(why) => return fail(&view, format!("Cannot fetch dependencies: {why}"), cx),
        };
        let Some(model) = self.hex.model.clone() else {
            return fail(
                &view,
                "The project is still loading: try again in a moment".into(),
                cx,
            );
        };
        if self.fetch.job.is_some() {
            return fail(
                &view,
                "A dependency fetch is still running: wait for it or cancel it".into(),
                cx,
            );
        }
        // Subscribed before anything is submitted, so no event of the job is missed.
        self.warm_ensure_events(cx);
        self.fetch.pending = None;
        let set = |view: &Asker, msg: &'static str, cx: &mut Context<Self>| view.applying(msg, cx);
        if self.editors.read(cx).is_open(&path) {
            let dirty = self.editors.read(cx).is_dirty_path(&path);
            self.fetch.pending = Some(Pending {
                path: path.clone(),
                plan,
                view: view.clone(),
                op: op.clone(),
                model,
                token,
                toolchain,
                tx: None,
            });
            if dirty {
                set(&view, "Saving mix.exs before the change…", cx);
                self.editors
                    .update(cx, |e, cx| e.save_path(&path, window, cx));
            } else {
                set(&view, "Taking the snapshot…", cx);
                self.fetch_snapshot_open(window, cx);
            }
            return;
        }
        set(
            &view,
            match op {
                DepOp::Add => "Adding and starting mix deps.get…",
                DepOp::Remove { .. } => "Removing and starting mix deps.unlock --unused…",
            },
            cx,
        );
        let p = path.clone();
        let plan2 = plan.clone();
        let command = op.command(&model);
        let shown = command.display();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let mut tx = DepTransaction::begin(&model, &p).map_err(|e| {
                        Stop::Failed(format!("Could not read mix.exs/mix.lock: {e}"))
                    })?;
                    match tx.apply(&plan2) {
                        Ok(_) => {}
                        Err(Conflict::Changed) => return Err(Stop::Replan),
                        Err(e) => return Err(Stop::Failed(e.to_string())),
                    }
                    tx.fetch(&job_queue(), &token, &toolchain, &command, Vec::new())
                        .map_err(|(_, e)| {
                            Stop::Failed(format!(
                                "mix.exs was changed, but {shown} did not start: {e}"
                            ))
                        })
                })
                .await;
            this.update_in(cx, |this, window, cx| match r {
                Ok(job) => this.fetch_submitted(job, path, &plan, op, false, window, cx),
                Err(Stop::Replan) => this.fetch_replan(&view, cx),
                Err(Stop::Failed(msg)) => view.failed(msg, cx),
            })
            .ok();
        })
        .detach();
    }

    /// The open document matches the disk: snapshot on a worker, then the edit in the
    /// editor and its save.
    fn fetch_snapshot_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.fetch.pending else {
            return;
        };
        let (model, path) = (p.model.clone(), p.path.clone());
        cx.spawn_in(window, async move |this, cx| {
            let tx = cx
                .background_executor()
                .spawn(async move { DepTransaction::begin(&model, &path) })
                .await;
            this.update_in(cx, |this, window, cx| this.fetch_edit_open(tx, window, cx))
                .ok();
        })
        .detach();
    }

    fn fetch_edit_open(
        &mut self,
        tx: std::io::Result<DepTransaction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut p) = self.fetch.pending.take() else {
            return;
        };
        if !p.view.is_applying(cx) {
            return; // cancelled in the package view
        }
        let tx = match tx {
            Ok(tx) => tx,
            Err(e) => {
                p.view
                    .failed(format!("Could not read mix.exs/mix.lock: {e}"), cx);
                return;
            }
        };
        let (path, plan) = (p.path.clone(), p.plan.clone());
        let r = self
            .editors
            .update(cx, |e, cx| e.apply_dep_plan(&path, &plan, window, cx));
        match r {
            Ok(()) => {
                p.tx = Some(tx);
                p.view.applying("Saving mix.exs…", cx);
                self.fetch.pending = Some(p);
                // After this effect cycle: the document adopts the edit from the editor's
                // event, delivered then; saving now would write the text from before.
                cx.defer_in(window, move |this, window, cx| {
                    this.editors
                        .update(cx, |e, cx| e.save_path(&path, window, cx))
                });
            }
            Err(None) => self.fetch_replan(&p.view, cx),
            Err(Some(why)) => p.view.failed(why, cx),
        }
    }

    /// The text changed since the preview: plan again (nothing has run).
    fn fetch_replan(&mut self, view: &Asker, cx: &mut Context<Self>) {
        match view {
            Asker::Add(v) => self.hex_replan(v.clone(), cx),
            Asker::Remove(v) => self.remove_replan(v.clone(), cx),
        }
    }

    /// An editor save landed (`EditorsEvent::Saved`): the step a pending add waits for.
    pub(super) fn fetch_saved(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.fetch.pending else {
            return;
        };
        if p.path != path {
            return;
        }
        if !p.view.is_applying(cx) {
            self.fetch.pending = None; // cancelled in the package view
            return;
        }
        if p.tx.is_none() {
            self.fetch_snapshot_open(window, cx);
            return;
        }
        if self.editors.read(cx).is_dirty_path(path) {
            // An older save, or typing since the edit: save what the buffer holds now.
            let path = path.to_owned();
            self.editors
                .update(cx, |e, cx| e.save_path(&path, window, cx));
            return;
        }
        let Some(stamp) = self.editors.read(cx).disk_stamp_of(path) else {
            return;
        };
        let Some(mut p) = self.fetch.pending.take() else {
            return;
        };
        let Some(mut tx) = p.tx.take() else { return };
        tx.edited(Stamp {
            len: stamp.len,
            hash: stamp.hash,
        });
        let command = p.op.command(&p.model);
        let shown = command.display();
        p.view.applying(format!("Starting {shown}…"), cx);
        let (token, toolchain) = (p.token.clone(), p.toolchain.clone());
        let (view, path, plan, op) = (p.view, p.path, p.plan, p.op);
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    tx.fetch(&job_queue(), &token, &toolchain, &command, Vec::new())
                        .map_err(|(_, e)| e.to_string())
                })
                .await;
            this.update_in(cx, |this, window, cx| match r {
                Ok(job) => this.fetch_submitted(job, path, &plan, op, true, window, cx),
                Err(e) => view.failed(
                    format!("mix.exs was saved with the change, but {shown} did not start: {e}"),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    /// The fetch is in the queue: show its panel (mix.exs open behind it at the new line).
    #[allow(clippy::too_many_arguments)]
    fn fetch_submitted(
        &mut self,
        job: FetchJob,
        path: PathBuf,
        plan: &EditPlan,
        op: DepOp,
        in_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = job.job().clone();
        log::info!(
            "hex: {} for {} as {}",
            if op == DepOp::Add {
                "fetching"
            } else {
                "unlocking"
            },
            plan.tuple,
            job.id()
        );
        self.close_aux(window, cx);
        let (kind, title, line) = match &op {
            DepOp::Add => (
                FetchKind::Add,
                plan.tuple.clone(),
                super::hex_flow::added_line(plan),
            ),
            DepOp::Remove { app, .. } => (
                FetchKind::Remove,
                app.clone(),
                Some(plan.preview.first_line),
            ),
        };
        self.open_file(path.clone(), line, window, cx);
        match &op {
            DepOp::Add => self.dependency_added(&path, plan, in_editor, cx),
            DepOp::Remove { app, .. } => self.dependency_removed(&path, app, in_editor, cx),
        }
        let model = self.hex.model.clone();
        let (cwd, lock) = match model.as_deref() {
            Some(m) => (
                ide_hex::planner::mix_command(m).cwd,
                m.probe
                    .as_ref()
                    .map_or_else(|| m.root.join("mix.lock"), |p| p.lockfile.clone()),
            ),
            None => (
                path.parent().map(Path::to_owned).unwrap_or_default(),
                PathBuf::new(),
            ),
        };
        let command = model
            .as_deref()
            .map_or_else(|| "mix deps.get".to_owned(), |m| op.command(m).display());
        let panel = cx.new(|cx| {
            FetchPanel::new(
                kind,
                title.clone().into(),
                path.clone(),
                command.clone().into(),
                cwd.clone(),
                cx,
            )
        });
        let sub = cx.subscribe_in(&panel, window, |this, _, ev: &FetchEvent, window, cx| {
            this.fetch_panel_event(ev, window, cx)
        });
        self.fetch.files = vec![path, lock];
        self.fetch.rollback = None;
        self.fetch.shown = 0;
        self.fetch.op = Some(op.clone());
        self.fetch.command = command.clone();
        self.fetch.panel = Some((panel, sub));
        self.fetch.handle = Some(handle.clone());
        // Also a row in the RUN dock, like every queue job.
        let root = cwd.clone();
        self.tests_ui.dock.update(cx, |d, cx| {
            d.add_mix(
                handle.clone(),
                match &op {
                    DepOp::Add => format!("{command} (add {title})"),
                    DepOp::Remove { .. } => format!("{command} (remove {title})"),
                }
                .into(),
                command.clone().into(),
                root,
                cx,
            )
        });
        let finished = matches!(handle.state(), Some(JobState::Finished(_)));
        self.fetch.job = Some(job);
        self.fetch_show(window, cx);
        self.fetch_state(cx);
        if finished {
            if let Some(rec) = handle.wait(Duration::ZERO) {
                self.fetch_finished(rec, cx);
            }
        } else {
            self.fetch_ensure_ticker(cx);
        }
    }

    /// Shows the last fetch's panel in the editor area ("Show Dependency Fetch").
    pub(super) fn fetch_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((panel, _)) = &self.fetch.panel else {
            self.status_notice(
                "No dependency fetch yet: add a dependency from Packages",
                cx,
            );
            return;
        };
        let panel = panel.clone();
        let focus = panel.focus_handle(cx);
        self.aux = Some(Aux::Fetch { view: panel });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Another folder: the panel and any offer go (nothing is written).
    /// A dependency fetch is running (Refresh Project asks first; ADR 1230).
    pub(super) fn fetch_running(&self) -> bool {
        self.fetch.job.is_some()
    }

    pub(super) fn fetch_reset(&mut self) {
        if let Some(j) = &self.fetch.job {
            j.cancel();
        }
        self.fetch = FetchUi::default();
    }

    fn fetch_panel_event(&mut self, ev: &FetchEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            FetchEvent::Close => self.close_aux(window, cx),
            FetchEvent::Cancel => {
                if let Some(j) = &self.fetch.job {
                    j.cancel();
                }
            }
            FetchEvent::Restore(file) => self.fetch_restore(*file, cx),
            FetchEvent::Reveal(p) => self.reveal_in_files(p.clone(), window, cx),
            FetchEvent::Docs(pkg, version) => {
                cx.open_url(&ide_hex::docs::hexdocs_url(pkg, version.as_deref()))
            }
            FetchEvent::Compile => self.run_mix(
                ide_mix::jobs::JobKind::Compile,
                Vec::new(),
                "mix compile".into(),
                window,
                cx,
            ),
            FetchEvent::Open(p) => {
                let p = p.clone();
                self.open_file(p, None, window, cx);
            }
        }
    }

    /// A queue event (forwarded by `warm_ensure_events`).
    pub(super) fn fetch_job_event(&mut self, ev: &JobEvent, cx: &mut Context<Self>) {
        let Some(id) = self.fetch.job.as_ref().map(FetchJob::id) else {
            return;
        };
        match ev {
            JobEvent::Finished(rec) if rec.id == id => self.fetch_finished((**rec).clone(), cx),
            JobEvent::Queued { id: j, .. }
            | JobEvent::Started { id: j, .. }
            | JobEvent::WaitingForMix { id: j, .. }
            | JobEvent::Resumed { id: j }
                if *j == id =>
            {
                self.fetch_state(cx)
            }
            _ => {}
        }
    }

    /// The panel's state line from the job's queue state.
    fn fetch_state(&mut self, cx: &mut Context<Self>) {
        let (Some(h), Some((panel, _))) = (&self.fetch.handle, &self.fetch.panel) else {
            return;
        };
        let cwd = self
            .fetch
            .files
            .first()
            .and_then(|p| p.parent())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let (text, waiting) = match h.state() {
            Some(JobState::Queued { position, .. }) => (
                if position <= 1 {
                    "Queued (next)".to_owned()
                } else {
                    format!("Queued ({position} ahead)")
                },
                false,
            ),
            Some(JobState::WaitingForMix { held_by, .. }) => (
                match held_by {
                    Some(pid) => format!("Waiting for Mix (held by process {pid})"),
                    None => "Waiting for Mix (another Mix holds its lock)".to_owned(),
                },
                true,
            ),
            Some(JobState::Running { .. }) => {
                (format!("Running `{}` in {cwd}", self.fetch.command), false)
            }
            _ => return,
        };
        panel.update(cx, |p, cx| p.set_state(text.into(), waiting, cx));
    }

    fn fetch_ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.fetch.ticker.is_some() {
            return;
        }
        self.fetch.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let go = this
                    .update(cx, |this, cx| this.fetch_poll_output(cx))
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
            this.update(cx, |this, _| this.fetch.ticker = None).ok();
        }));
    }

    /// New output for the panel; returns whether the fetch still runs.
    fn fetch_poll_output(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(h), Some((panel, _))) = (&self.fetch.handle, &self.fetch.panel) else {
            return false;
        };
        if let Some(out) = h.output(0)
            && out.bytes.len() != self.fetch.shown
        {
            self.fetch.shown = out.bytes.len();
            let text = String::from_utf8_lossy(&out.bytes).into_owned();
            panel.update(cx, |p, cx| p.set_output(&text, cx));
        }
        self.fetch.job.is_some()
    }

    /// The job ended: the outcome is computed on a worker (lock read and diffed, downloads
    /// listed, diffs parsed), then shown.
    fn fetch_finished(&mut self, record: ide_mix::jobs::Record, cx: &mut Context<Self>) {
        let Some(job) = self.fetch.job.take() else {
            return;
        };
        let Some((panel, _)) = &self.fetch.panel else {
            return;
        };
        let panel = panel.downgrade();
        let cwd = self
            .hex
            .model
            .as_deref()
            .map(|m| ide_hex::planner::mix_command(m).cwd)
            .unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let (data, output, rollback) = cx
                .background_executor()
                .spawn(async move {
                    let outcome = job.finish(record);
                    outcome_data(outcome, &cwd)
                })
                .await;
            this.update(cx, |this, cx| {
                let resolved = data.kind == OutcomeKind::Resolved;
                log::info!("hex: fetch ended: {:?} ({})", data.kind, data.status);
                panel
                    .update(cx, |p, cx| p.set_outcome(data, &output, cx))
                    .ok();
                this.fetch.rollback = rollback.map(|r| Arc::new(Mutex::new(r)));
                if resolved {
                    this.fetch_resolved(cx);
                    if let Some(DepOp::Remove { app, clean: true }) = this.fetch.op.clone() {
                        this.fetch_clean(app, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Success: re-probe (mix.lock is a trigger, ADR 0134), tell Expert, reload PACKAGES.
    fn fetch_resolved(&mut self, cx: &mut Context<Self>) {
        let files = self.fetch.files.clone();
        self.services.update(cx, |s, cx| {
            for f in &files {
                s.file_changed(f, cx);
            }
        });
        let client = self.services.read(cx).client();
        if let Some(session) = client.borrow().session() {
            let changes: Vec<_> = files
                .iter()
                .filter(|f| !f.as_os_str().is_empty())
                .map(|f| (f.clone(), ide_lsp::FileChange::Changed))
                .collect();
            session.files_changed(&changes);
        }
        self.hex_reload_deps(cx);
    }

    /// After a successful removal with "also delete": `mix deps.clean <app>` as a user job
    /// (submitted and awaited on a worker; the panel shows its state).
    fn fetch_clean(&mut self, app: String, cx: &mut Context<Self>) {
        let (Some(model), Some((panel, _))) = (self.hex.model.clone(), &self.fetch.panel) else {
            return;
        };
        let panel = panel.downgrade();
        let (token, toolchain) = match self.services.read(cx).mix_context() {
            Ok(c) => c,
            Err(why) => {
                let msg = format!("deps/{app} was kept: {why}");
                panel
                    .update(cx, |p, cx| p.set_clean(CleanState::Failed(msg.into()), cx))
                    .ok();
                return;
            }
        };
        let cmd = ide_hex::planner::clean_command(&model, &app);
        let shown = cmd.display();
        panel
            .update(cx, |p, cx| {
                p.set_clean(CleanState::Running(format!("Running {shown}…").into()), cx)
            })
            .ok();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let req = ide_mix::jobs::JobRequest::new(
                        ide_mix::jobs::JobKind::Task(cmd.args[0].clone()),
                        &cmd.cwd,
                    )
                    .args(&cmd.args[1..]);
                    let job = job_queue()
                        .submit(&token, &toolchain, req)
                        .map_err(|e| e.to_string())?;
                    job.wait(Duration::from_secs(600))
                        .ok_or_else(|| "still running after 10 minutes".to_owned())
                })
                .await;
            let state = match r {
                Ok(rec) if rec.outcome.success() => {
                    CleanState::Done(format!("Deleted deps/{app} ({shown})").into())
                }
                Ok(rec) => CleanState::Failed(
                    format!(
                        "{shown} did not finish: {:?}; deps/{app} may remain",
                        rec.outcome
                    )
                    .into(),
                ),
                Err(e) => CleanState::Failed(format!("{shown} did not start: {e}").into()),
            };
            log::info!("hex: {shown}: {state:?}");
            panel.update(cx, |p, cx| p.set_clean(state, cx)).ok();
            this.update(cx, |this, cx| this.hex_reload_deps(cx)).ok();
        })
        .detach();
    }

    /// `mix.exs` or `mix.lock` changed on disk while the rollback section is shown: its
    /// states are made again on a worker (two reads and hashes).
    pub(super) fn fetch_file_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.fetch.files.iter().any(|f| f == path) {
            return;
        }
        let Some(rb) = self.fetch.rollback.clone() else {
            return;
        };
        let Some((panel, _)) = &self.fetch.panel else {
            return;
        };
        if !panel.read(cx).offers_rollback() {
            return;
        }
        let panel = panel.downgrade();
        cx.spawn(async move |_, cx| {
            let rows = cx
                .background_executor()
                .spawn(async move {
                    let mut r = rb.lock().unwrap_or_else(|p| p.into_inner());
                    r.refresh();
                    rollback_rows(&r, None)
                })
                .await;
            panel.update(cx, |p, cx| p.set_rollback(rows, cx)).ok();
        })
        .detach();
    }

    /// A Restore click: the core re-checks and writes on a worker; a file changed
    /// meanwhile is refused and its row shows the new state.
    fn fetch_restore(&mut self, file: DepFile, cx: &mut Context<Self>) {
        let Some(rb) = self.fetch.rollback.clone() else {
            return;
        };
        let Some((panel, _)) = &self.fetch.panel else {
            return;
        };
        let panel = panel.downgrade();
        cx.spawn(async move |this, cx| {
            let (rows, msg) = cx
                .background_executor()
                .spawn(async move {
                    let mut r = rb.lock().unwrap_or_else(|p| p.into_inner());
                    let res = r.restore(file);
                    let msg = match &res {
                        Ok(()) => format!("Restored {}", file.label()),
                        Err(RestoreError::NotRestorable(_)) => format!(
                            "{} changed since the offer was made: it was left alone",
                            file.label()
                        ),
                        Err(RestoreError::Io(e)) => {
                            format!("Could not restore {}: {e}", file.label())
                        }
                    };
                    let err = match res {
                        Err(RestoreError::Io(e)) => Some((file, e.to_string())),
                        _ => None,
                    };
                    (rollback_rows(&r, err), msg)
                })
                .await;
            log::info!("hex: {msg}");
            panel.update(cx, |p, cx| p.set_rollback(rows, cx)).ok();
            this.update(cx, |this, cx| this.status_notice(msg, cx)).ok();
        })
        .detach();
    }
}

/// The panel's data for an outcome, the full output, and the rollback offer if any. Runs
/// on a worker (diffs).
fn outcome_data(outcome: FetchOutcome, cwd: &Path) -> (OutcomeData, String, Option<Rollback>) {
    let record = outcome.record().clone();
    let ran = record
        .started
        .and_then(|s| record.stopped.duration_since(s).ok())
        .unwrap_or_default();
    let exit = match &record.outcome {
        Outcome::Completed {
            exit: Some(ide_proc::ExitInfo::Code(c)),
        } => format!("exit {c}"),
        Outcome::Completed { .. } => "exit unknown".to_owned(),
        Outcome::Cancelled { .. } => "cancelled".to_owned(),
        Outcome::Revoked { .. } => "stopped: trust revoked".to_owned(),
        Outcome::FailedToSpawn { message, .. } => format!("could not start: {message}"),
    };
    let status: SharedString = format!("{exit} · {:.1} s", ran.as_secs_f64()).into();
    let rec_line: SharedString = format!(
        "queued {:.1} s · waited for Mix {:.1} s · in {}",
        record.queue_wait.as_secs_f64(),
        record.mix_lock_wait.as_secs_f64(),
        record.cwd.strip_prefix(cwd).map_or_else(
            |_| record.cwd.display().to_string(),
            |r| if r.as_os_str().is_empty() {
                "the project root".to_owned()
            } else {
                r.display().to_string()
            }
        )
    )
    .into();
    match outcome {
        FetchOutcome::Resolved(r) => {
            let output = String::from_utf8_lossy(&r.output).into_owned();
            let data = OutcomeData {
                kind: OutcomeKind::Resolved,
                status,
                record: rec_line,
                lock_rows: lock_rows(&r.lock),
                lock_diff: text_diff(
                    r.lock.before.as_deref(),
                    r.lock.after.as_deref(),
                    "mix.lock",
                ),
                installed: r
                    .installed
                    .iter()
                    .map(|i| {
                        let package = r
                            .lock
                            .added
                            .iter()
                            .chain(r.lock.changed.iter().map(|(_, n)| n))
                            .find(|e| e.app == i.app)
                            .and_then(|e| e.package().map(str::to_owned));
                        InstalledRow {
                            app: i.app.clone(),
                            package,
                            version: i.version.clone(),
                            dir: i.dir.clone(),
                            present: i.present,
                        }
                    })
                    .collect(),
                rollback: Vec::new(),
                downloads: Vec::new(),
            };
            (data, output, None)
        }
        FetchOutcome::Failed(f) | FetchOutcome::Cancelled(f) => {
            let cancelled = matches!(f.record.outcome, Outcome::Cancelled { .. });
            let output = String::from_utf8_lossy(&f.output).into_owned();
            let mut downloads = f.rollback.new_deps.clone();
            downloads.extend(f.rollback.new_build.iter().cloned());
            let data = OutcomeData {
                kind: if cancelled {
                    OutcomeKind::Cancelled
                } else {
                    OutcomeKind::Failed
                },
                status,
                record: rec_line,
                lock_rows: Vec::new(),
                lock_diff: Vec::new(),
                installed: Vec::new(),
                rollback: rollback_rows(&f.rollback, None),
                downloads,
            };
            (data, output, Some(f.rollback))
        }
    }
}

/// `+ mint 1.7.1`, `jason 1.4.4 → 1.4.5`, `− old 0.1.0`.
pub(super) fn lock_rows(lock: &LockChange) -> Vec<SharedString> {
    let v = |e: &ide_hex::LockEntry| e.version().map(|v| format!(" {v}")).unwrap_or_default();
    let mut rows: Vec<SharedString> = lock
        .added
        .iter()
        .map(|e| format!("+ {}{}", e.app, v(e)).into())
        .collect();
    rows.extend(lock.changed.iter().map(|(a, b)| {
        let (va, vb) = (a.version().unwrap_or("?"), b.version().unwrap_or("?"));
        if va == vb {
            format!("~ {} {va} (source changed)", b.app).into()
        } else {
            format!("~ {} {va} → {vb}", b.app).into()
        }
    }));
    rows.extend(
        lock.removed
            .iter()
            .map(|e| format!("− {}{}", e.app, v(e)).into()),
    );
    rows
}

/// The rollback rows (with conflict diffs) for `r`; `err` marks a failed restore.
fn rollback_rows(r: &Rollback, err: Option<(DepFile, String)>) -> Vec<RollbackRow> {
    r.files()
        .iter()
        .map(|f| {
            let (state, diff) = match &f.state {
                _ if err.as_ref().is_some_and(|(file, _)| *file == f.file) => (
                    RowState::Error(err.as_ref().map(|e| e.1.clone()).unwrap_or_default().into()),
                    Vec::new(),
                ),
                RollbackState::Restorable => (RowState::Restorable, Vec::new()),
                RollbackState::Unchanged => (RowState::Unchanged, Vec::new()),
                RollbackState::Restored => (RowState::Restored, Vec::new()),
                RollbackState::Conflict { snapshot, current } => {
                    let text = |b: &Option<Vec<u8>>| {
                        b.as_ref().map(|b| String::from_utf8_lossy(b).into_owned())
                    };
                    (
                        RowState::Conflict,
                        text_diff(
                            text(snapshot).as_deref(),
                            text(current).as_deref(),
                            f.file.label(),
                        ),
                    )
                }
            };
            RollbackRow {
                file: f.file,
                path: f.path.clone(),
                state,
                diff,
            }
        })
        .collect()
}

/// The diff `before` → `after` as `Diff` files (empty when equal).
fn text_diff(
    before: Option<&str>,
    after: Option<&str>,
    name: &str,
) -> Vec<gpui_kit::component::diff::DiffFile> {
    let (a, b) = (before.unwrap_or(""), after.unwrap_or(""));
    if a == b {
        return Vec::new();
    }
    let d = ide_git::FileDiff::compute(a.as_bytes(), b.as_bytes(), ide_git::DiffOptions::default());
    crate::diff_view::Computed::from_diff(&d, &format!("a/{name}"), &format!("b/{name}")).files
}

#[cfg(test)]
mod tests {
    use super::{LockChange, lock_rows, text_diff};

    #[test]
    fn lock_rows_read_like_the_readme() {
        let before = "%{\n  \"jason\": {:hex, :jason, \"1.4.4\", \"a\", [:mix], [], \"hexpm\", \"b\"},\n  \"old\": {:hex, :old, \"0.1.0\", \"c\", [:mix], [], \"hexpm\", \"d\"},\n}\n";
        let after = "%{\n  \"jason\": {:hex, :jason, \"1.4.5\", \"e\", [:mix], [], \"hexpm\", \"f\"},\n  \"mint\": {:hex, :mint, \"1.7.1\", \"g\", [:mix], [], \"hexpm\", \"h\"},\n}\n";
        let lock = LockChange::diff(Some(before.into()), Some(after.into()));
        let rows: Vec<String> = lock_rows(&lock).iter().map(|s| s.to_string()).collect();
        assert_eq!(
            rows,
            ["+ mint 1.7.1", "~ jason 1.4.4 → 1.4.5", "− old 0.1.0"]
        );
        assert!(!text_diff(Some(before), Some(after), "mix.lock").is_empty());
        assert!(text_diff(Some(after), Some(after), "mix.lock").is_empty());
    }
}
