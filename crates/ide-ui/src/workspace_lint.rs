//! Credo and Dialyzer in Problems (C-22; ADRs 0830–0842).
//!
//! - **When.** Only in a trusted folder whose project depends on `credo` / `dialyxir`
//!   ([`Linters::detect`] reads the model; nothing runs to find out). Credo runs on the
//!   saved files ([`SaveScheduler`]: debounced, coalesced, deferred while a test run is
//!   queued or running, cancelled when one is requested) and on demand (Run Credo);
//!   Dialyzer only on demand (Run Dialyzer). An untrusted folder has no `TrustedProject`
//!   token, so `job_queue().submit` cannot be reached (G9).
//! - **How.** Through the C-05 job queue as user jobs in the tool's `MIX_ENV` (`dev`: a
//!   different build root from the test runs, so they never queue in front of a test).
//!   On-demand runs are listed in the RUN dock like any Mix job (their output, Cancel);
//!   save runs are not, unless they fail.
//! - **Off the UI thread.** A 250 ms ticker reads Dialyzer's progress lines while a run
//!   lasts; parsing the result, reading the reported files and placing the issues on
//!   their lines happen on the background executor. The save handler records the path and
//!   arms one timer; nothing else runs on the save path.
//! - **Explanations** come from the installed packages' own docs (`Code.fetch_docs` on
//!   their `ebin`, through `ide_hex::docs`), read once per folder when the first issue of
//!   that tool arrives: Credo's `## Explanation` section, Dialyxir's warning modules.
//! - **A dependency that does not compile** (ADR 1001): when a run fails with Mix's "could
//!   not compile dependency :x", the toolbar says so in plain words (an interrupted build
//!   when the files show one) and offers **Rebuild x**: a Mix job that removes the
//!   dependency's generated parser and lexer sources and runs `mix deps.compile x --force`
//!   (listed in the RUN dock), then the tool runs again.
//! - **Shared PLTs** (ADR 1163): the Erlang and Elixir PLTs are one set of files for every
//!   project, written in place. A Dialyzer run starts only while it holds
//!   [`PltLock`] (in the cache folder, so across windows and Iridis processes) and lets go
//!   once its progress reaches the project's own PLT. A second run waits, says so in the
//!   toolbar, and Cancel stops the wait.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_hex::docs::{Anchor, Block, DocText, InstalledDocsRequest, SanitizedDoc};
use ide_mix::deps_build;
use ide_mix::jobs::{JobHandle, JobState, Origin, Outcome, Stream};
use ide_mix::lint::dialyzer::PltLock;
use ide_mix::lint::disable::CommentStyle;
use ide_mix::lint::schedule::{Decision, SaveScheduler};
use ide_mix::lint::{
    Issue, Linters, Scope, Tool, credo, credo_request, dialyzer, dialyzer_request, resolve,
};
use ide_mix::project::ProjectModel;

use super::Workspace;
use crate::exunit_ui::dock::mix_command;
use crate::problems::{LintDocs, Producer, ToolState};
use crate::services::{job_queue, supervisor};
use crate::status::WarmTone;

/// The progress ticker's period while a run lasts.
const TICK: Duration = Duration::from_millis(250);
/// How often a deferred save run asks again whether the test run is over.
const DEFERRED_POLL: Duration = Duration::from_millis(500);
/// Reading a package's docs gives up after this.
const DOCS_TIMEOUT: Duration = Duration::from_secs(30);
/// Source files read to learn the project's disable-comment style.
const STYLE_FILES: usize = 4000;

/// One tool's run state.
#[derive(Default)]
struct Run {
    handle: Option<JobHandle>,
    /// Started by a save.
    from_save: bool,
    /// The files checked (`None`: the project).
    scope: Option<Vec<PathBuf>>,
    started: Option<Instant>,
    task: Option<Task<()>>,
    /// Dialyzer's progress, from its stdout.
    progress: Option<dialyzer::Progress>,
    /// The last run's result ("No issues · 0.5 s") or failure.
    last: Option<SharedString>,
    failed: bool,
    /// The last run failed because Mix could not compile this dependency: (name, what
    /// happened in plain words). Offered as Rebuild (ADR 1001).
    rebuild: Option<(String, String)>,
    /// The handle is a rebuild of this dependency, not the tool's run.
    rebuilding: Option<String>,
    /// Dialyzer waits for the shared-PLT lock before it is submitted (ADR 1163).
    waiting: Option<Task<()>>,
    /// The wait has lasted past a first try (the toolbar says so).
    waiting_shown: bool,
}

impl Run {
    /// Running, or waiting to start.
    fn busy(&self) -> bool {
        self.handle.is_some() || self.waiting.is_some()
    }
}

/// The window's Credo and Dialyzer state.
#[derive(Default)]
pub(super) struct LintUi {
    model: Option<Arc<ProjectModel>>,
    linters: Linters,
    sched: Option<SaveScheduler>,
    /// The `credo.on_save` setting.
    on_save: bool,
    timer: Option<Task<()>>,
    credo: Run,
    dialyzer: Run,
    docs: Rc<LintDocs>,
    /// The docs of (Credo, Dialyzer) were asked for in this folder.
    docs_asked: [bool; 2],
    docs_tasks: Vec<Task<()>>,
    /// The project's disable-comment style, once learned (with the first Credo result).
    style: Option<CommentStyle>,
}

impl LintUi {
    pub(super) fn new() -> LintUi {
        LintUi {
            on_save: crate::settings::Lint::default().credo_on_save,
            ..LintUi::default()
        }
    }

    fn run(&self, tool: Tool) -> &Run {
        match tool {
            Tool::Credo => &self.credo,
            Tool::Dialyzer => &self.dialyzer,
        }
    }

    fn run_mut(&mut self, tool: Tool) -> &mut Run {
        match tool {
            Tool::Credo => &mut self.credo,
            Tool::Dialyzer => &mut self.dialyzer,
        }
    }
}

/// What a finished run produced (computed off the UI thread).
enum Parsed {
    Issues {
        issues: Vec<Issue>,
        style: Option<CommentStyle>,
    },
    Cancelled,
    /// Why, and the dependency Mix could not compile (name, plain words), if that was it.
    Failed(String, Option<(String, String)>),
}

impl Workspace {
    /// Startup: reads `credo.on_save` off the UI thread.
    pub(super) fn lint_init(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            let s = cx
                .background_executor()
                .spawn(async move { crate::settings::Settings::load().lint })
                .await;
            this.update(cx, |this, _| {
                this.lint.on_save = s.credo_on_save;
                if let Some(sched) = &mut this.lint.sched {
                    sched.set_enabled(s.credo_on_save);
                }
            })
            .ok();
        });
        // Detached, not in `self.tasks`: `open_folder` (called right after this at startup)
        // drops those, which cancelled the read before it ran (DBG-09 found it).
        task.detach();
    }

    /// A folder is opening, or trust changed: the old folder's runs end (cancelled), its
    /// results stay until the new model says otherwise.
    pub(super) fn lint_reset(&mut self, cx: &mut Context<Self>) {
        for tool in [Tool::Credo, Tool::Dialyzer] {
            let run = self.lint.run_mut(tool);
            if let Some(h) = run.handle.take() {
                h.cancel();
            }
            *run = Run::default();
        }
        self.lint.timer = None;
        if let Some(root) = self.lint.sched.as_ref().map(|s| s.root().to_owned()) {
            let mut s = SaveScheduler::new(root);
            s.set_enabled(self.lint.on_save);
            self.lint.sched = Some(s);
        }
        self.lint_push(cx);
    }

    /// Opening another folder: forget this one's tools, docs and style.
    pub(super) fn lint_open(&mut self, cx: &mut Context<Self>) {
        self.lint_reset(cx);
        let on_save = self.lint.on_save;
        self.lint = LintUi {
            on_save,
            ..LintUi::default()
        };
        self.lint_push(cx);
    }

    /// A new project model: which tools the project has.
    pub(super) fn lint_model(&mut self, model: &Arc<ProjectModel>, cx: &mut Context<Self>) {
        let linters = Linters::detect(model);
        let same_root = self
            .lint
            .model
            .as_ref()
            .is_some_and(|m| m.root == model.root);
        self.lint.model = Some(model.clone());
        if same_root && linters == self.lint.linters {
            return;
        }
        if !same_root {
            self.lint.docs = Rc::default();
            self.lint.docs_asked = [false; 2];
            self.lint.style = None;
        }
        self.lint.linters = linters;
        self.lint.sched = self.lint.linters.credo.as_ref().map(|d| {
            let mut s = SaveScheduler::new(d.root.clone());
            s.set_enabled(self.lint.on_save);
            s
        });
        self.lint_push(cx);
    }

    /// Trust or the toolchain changed: the toolbar's Run buttons follow.
    pub(super) fn lint_runnable_changed(&mut self, cx: &mut Context<Self>) {
        if !self.services.read(cx).trusted() {
            self.lint_reset(cx);
        }
        self.lint_push(cx);
    }

    /// A file was saved: Credo checks it after the debounce (one insert and a timer).
    pub(super) fn lint_saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        let trusted = self.services.read(cx).trusted();
        let Some(s) = &mut self.lint.sched else {
            return;
        };
        if s.note_save(path, trusted, Instant::now()) {
            self.lint_poll(cx);
        }
    }

    /// A test run was requested: a save run of Credo makes way (its files are checked
    /// again after the test run).
    pub(super) fn lint_test_run_requested(&mut self, cx: &mut Context<Self>) {
        let cancel = self
            .lint
            .sched
            .as_mut()
            .is_some_and(|s| s.test_run_requested());
        if cancel
            && self.lint.credo.from_save
            && let Some(h) = &self.lint.credo.handle
        {
            log::info!("lint: credo (save) cancelled for a test run");
            h.cancel();
        }
        let _ = cx;
    }

    /// Asks the scheduler what to do now and does it (or arms the timer for later).
    fn lint_poll(&mut self, cx: &mut Context<Self>) {
        let trusted = self.services.read(cx).trusted();
        let tests_busy = self.tests_ui.service.read(cx).active_run().is_some();
        let Some(s) = &mut self.lint.sched else {
            return;
        };
        let wait = match s.poll(Instant::now(), trusted, tests_busy) {
            Decision::Idle => None,
            Decision::Waiting { until } => Some(until.saturating_duration_since(Instant::now())),
            Decision::Deferred => Some(DEFERRED_POLL),
            Decision::Start(scope) => {
                self.lint_start(Tool::Credo, scope, true, cx);
                None
            }
        };
        self.lint.timer = wait.map(|d| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(d).await;
                this.update(cx, |this, cx| {
                    this.lint.timer = None;
                    this.lint_poll(cx);
                })
                .ok();
            })
        });
    }

    /// Run Credo / Run Dialyzer (the command, the Problems toolbar).
    pub(super) fn lint_run(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if self.lint.linters.get(tool).is_none() {
            let msg = format!(
                "{}: this project does not depend on {}",
                tool.label(),
                tool.package()
            );
            self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            return;
        }
        if self.lint.run(tool).busy() {
            if tool == Tool::Credo && self.lint.credo.from_save {
                // The project run covers the saved files.
                if let Some(h) = self.lint.credo.handle.take() {
                    h.cancel();
                }
                self.lint.credo.task = None;
                if let Some(s) = &mut self.lint.sched {
                    s.finished(Instant::now());
                }
            } else {
                let msg = format!("{} is already running", tool.label());
                self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                return;
            }
        }
        if tool == Tool::Credo
            && let Some(s) = &mut self.lint.sched
        {
            s.covered_by_project_run();
        }
        self.lint_start(tool, Scope::Project, false, cx);
    }

    /// Rebuild (ADR 1001): the dependency the last run could not compile, then the tool's
    /// project run again. The rebuild is a Mix job in the tool's environment, in the RUN
    /// dock; it holds the tool's slot, so the toolbar shows it and Cancel stops it.
    pub(super) fn lint_rebuild(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let Some((name, _)) = self.lint.run(tool).rebuild.clone() else {
            return;
        };
        if self.lint.run(tool).busy() {
            return;
        }
        let Some(dep) = self.lint.linters.get(tool).cloned() else {
            return;
        };
        let (token, toolchain) = match self.services.read(cx).mix_context() {
            Ok(c) => c,
            Err(why) => {
                let msg = format!("Rebuild {name}: {why}");
                self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                return;
            }
        };
        let mut req = deps_build::rebuild_request(&dep.root, &name, &dep.mix_env)
            .origin(Origin::User)
            .source_version(self.tests_ui.saves);
        if let Some(bp) = self.tests_ui.service.read(cx).build_path_for(&dep.mix_env) {
            req = req.build_path(bp);
        }
        let args: Vec<String> = req
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let command: SharedString = mix_command(&req.kind, &args).into();
        match job_queue().submit(&token, &toolchain, req) {
            Ok(handle) => {
                log::info!("lint: rebuilding {name} as {}", handle.id());
                let title: SharedString = format!("Rebuild {name}").into();
                let h = handle.clone();
                let cwd = dep.root.clone();
                self.tests_ui
                    .dock
                    .update(cx, |d, cx| d.add_mix(h, title, command, cwd, cx));
                let task = self.lint_rebuild_watch(tool, name.clone(), handle.clone(), cx);
                let run = self.lint.run_mut(tool);
                run.handle = Some(handle);
                run.task = Some(task);
                run.rebuilding = Some(name);
                run.started = Some(Instant::now());
            }
            Err(e) => {
                let msg = format!("Rebuild {name}: could not start: {e}");
                self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            }
        }
        self.lint_push(cx);
    }

    /// Follows a rebuild; when it succeeds, the tool runs on the project.
    fn lint_rebuild_watch(
        &mut self,
        tool: Tool,
        name: String,
        handle: JobHandle,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let over = !matches!(
                    handle.state(),
                    Some(
                        JobState::Queued { .. }
                            | JobState::Running { .. }
                            | JobState::WaitingForMix { .. }
                    )
                );
                if this.update(cx, |this, cx| this.lint_push(cx)).is_err() {
                    return;
                }
                if over {
                    break;
                }
            }
            let outcome = match handle.state() {
                Some(JobState::Finished(o)) => Some(o),
                _ => None,
            };
            let ok = outcome.as_ref().is_some_and(Outcome::success);
            let cancelled = matches!(outcome, Some(Outcome::Cancelled { .. }));
            this.update(cx, |this, cx| {
                let run = this.lint.run_mut(tool);
                if run.handle.as_ref().is_none_or(|h| h.id() != handle.id()) {
                    return;
                }
                run.handle = None;
                run.task = None;
                run.rebuilding = None;
                run.started = None;
                if ok {
                    run.rebuild = None;
                    run.last = Some(format!("{name} rebuilt").into());
                    run.failed = false;
                    this.lint_start(tool, Scope::Project, false, cx);
                } else {
                    run.last = Some(if cancelled {
                        format!("the rebuild of {name} was cancelled").into()
                    } else {
                        format!("the rebuild of {name} failed (see RUN)").into()
                    });
                    run.failed = !cancelled;
                    this.lint_push(cx);
                }
            })
            .ok();
        })
    }

    /// Cancel (the toolbar, the command): every Credo and Dialyzer run.
    pub(super) fn lint_cancel(&mut self, tool: Option<Tool>, cx: &mut Context<Self>) {
        let mut any = false;
        for t in [Tool::Credo, Tool::Dialyzer] {
            if tool.is_some_and(|x| x != t) {
                continue;
            }
            if let Some(h) = &self.lint.run(t).handle {
                h.cancel();
                any = true;
            }
            let run = self.lint.run_mut(t);
            if run.waiting.take().is_some() {
                run.waiting_shown = false;
                run.last = Some("cancelled".into());
                run.failed = false;
                any = true;
            }
        }
        if any {
            self.lint_push(cx);
        }
        if !any {
            self.status.update(cx, |s, cx| {
                s.notice("No Credo or Dialyzer run to cancel".into(), cx)
            });
        }
    }

    /// Toggle Credo on Save (persisted).
    pub(super) fn lint_toggle_on_save(&mut self, cx: &mut Context<Self>) {
        let on = !self.lint.on_save;
        self.lint.on_save = on;
        if let Some(s) = &mut self.lint.sched
            && s.set_enabled(on)
            && self.lint.credo.from_save
            && let Some(h) = &self.lint.credo.handle
        {
            h.cancel();
        }
        cx.background_executor()
            .spawn(async move { crate::settings::Settings::update(|s| s.lint.credo_on_save = on) })
            .detach();
        let msg = match (on, self.lint.linters.credo.is_some()) {
            (true, true) => "Credo on save: on",
            (true, false) => "Credo on save: on (for projects that depend on credo)",
            (false, _) => "Credo on save: off (Run Credo checks the project)",
        };
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
    }

    fn lint_start(&mut self, tool: Tool, scope: Scope, from_save: bool, cx: &mut Context<Self>) {
        match tool {
            Tool::Dialyzer => self.lint_wait_plt(scope, from_save, cx),
            Tool::Credo => self.lint_submit(tool, scope, from_save, None, cx),
        }
    }

    /// Dialyzer: takes the shared-PLT lock (off the UI thread, every tick while another
    /// run holds it), then submits (ADR 1163). A lock that cannot be made (no cache
    /// folder, an I/O error) is logged and the run goes ahead without it, as before.
    fn lint_wait_plt(&mut self, scope: Scope, from_save: bool, cx: &mut Context<Self>) {
        let Some(dir) = crate::paths::cache_dir().map(|d| d.join("locks")) else {
            self.lint_submit(Tool::Dialyzer, scope, from_save, None, cx);
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let mut shown = false;
            let lock = loop {
                let d = dir.clone();
                let got = cx
                    .background_executor()
                    .spawn(async move { PltLock::try_take(&d) })
                    .await;
                match got {
                    Ok(Some(lock)) => break Some(lock),
                    Ok(None) => {
                        if !shown {
                            shown = true;
                            log::info!("lint: Dialyzer waits for another run's shared PLTs");
                            let ok = this.update(cx, |this, cx| {
                                this.lint.dialyzer.waiting_shown = true;
                                this.lint_push(cx);
                            });
                            if ok.is_err() {
                                return;
                            }
                        }
                        cx.background_executor().timer(TICK).await;
                    }
                    Err(e) => {
                        log::warn!("lint: no shared-PLT lock ({e}); Dialyzer runs without it");
                        break None;
                    }
                }
            };
            this.update(cx, |this, cx| {
                let run = &mut this.lint.dialyzer;
                run.waiting = None;
                run.waiting_shown = false;
                this.lint_submit(Tool::Dialyzer, scope, from_save, lock, cx);
            })
            .ok();
        });
        let run = &mut self.lint.dialyzer;
        run.waiting = Some(task);
        run.waiting_shown = false;
        self.lint_push(cx);
    }

    fn lint_submit(
        &mut self,
        tool: Tool,
        scope: Scope,
        from_save: bool,
        lock: Option<PltLock>,
        cx: &mut Context<Self>,
    ) {
        let finished_save = |this: &mut Self| {
            if from_save && let Some(s) = &mut this.lint.sched {
                s.finished(Instant::now());
            }
        };
        let Some(dep) = self.lint.linters.get(tool).cloned() else {
            finished_save(self);
            return;
        };
        let (token, toolchain) = match self.services.read(cx).mix_context() {
            Ok(c) => c,
            Err(why) => {
                finished_save(self);
                if !from_save {
                    let msg = format!("{}: {why}", tool.label());
                    self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                }
                self.lint_push(cx);
                return;
            }
        };
        let mut req = match tool {
            Tool::Credo => credo_request(&dep, &scope),
            Tool::Dialyzer => dialyzer_request(&dep),
        }
        .origin(Origin::User)
        .source_version(self.tests_ui.saves);
        if let Some(bp) = self.tests_ui.service.read(cx).build_path_for(&dep.mix_env) {
            req = req.build_path(bp);
        }
        let args: Vec<String> = req
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let command: SharedString = mix_command(&req.kind, &args).into();
        let files = match &scope {
            Scope::Project => None,
            Scope::Files(f) => Some(f.clone()),
        };
        match job_queue().submit(&token, &toolchain, req) {
            Ok(handle) => {
                log::info!(
                    "lint: {} queued as {} ({})",
                    tool.label(),
                    handle.id(),
                    files.as_ref().map_or("project".to_owned(), |f| format!(
                        "{} saved file(s)",
                        f.len()
                    ))
                );
                if !from_save {
                    let title: SharedString = tool.label().into();
                    let cwd = dep.cwd.clone();
                    let h = handle.clone();
                    self.tests_ui
                        .dock
                        .update(cx, |d, cx| d.add_mix(h, title, command, cwd, cx));
                }
                let task = self.lint_watch(tool, handle.clone(), dep.cwd.clone(), lock, cx);
                let run = self.lint.run_mut(tool);
                *run = Run {
                    handle: Some(handle),
                    from_save,
                    scope: files,
                    started: Some(Instant::now()),
                    task: Some(task),
                    progress: (tool == Tool::Dialyzer).then(dialyzer::Progress::default),
                    last: run.last.take(),
                    failed: false,
                    rebuild: None,
                    rebuilding: None,
                    waiting: None,
                    waiting_shown: false,
                };
            }
            Err(e) => {
                finished_save(self);
                let run = self.lint.run_mut(tool);
                run.last = Some(format!("could not start: {e}").into());
                run.failed = true;
            }
        }
        self.lint_push(cx);
    }

    /// Follows a run: Dialyzer's progress while it lasts, then the result, parsed and
    /// placed off the UI thread. The shared-PLT `lock` is let go once the progress is past
    /// the shared PLTs, or when the run ends (ADR 1163).
    fn lint_watch(
        &mut self,
        tool: Tool,
        handle: JobHandle,
        cwd: PathBuf,
        lock: Option<PltLock>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let style = self.lint.style;
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let mut lock = lock;
            let mut since = 0;
            let mut partial = String::new();
            let mut progress = dialyzer::Progress::default();
            loop {
                cx.background_executor().timer(TICK).await;
                let over = !matches!(
                    handle.state(),
                    Some(
                        JobState::Queued { .. }
                            | JobState::Running { .. }
                            | JobState::WaitingForMix { .. }
                    )
                );
                if tool == Tool::Dialyzer
                    && let Some(o) = handle.stream_output(Stream::Stdout, since)
                    && o.next != since
                {
                    since = o.next;
                    partial.push_str(&String::from_utf8_lossy(&o.bytes));
                    let mut lines = partial.split('\n').map(str::to_owned).collect::<Vec<_>>();
                    partial = lines.pop().unwrap_or_default();
                    for l in &lines {
                        progress.feed(l);
                    }
                    if progress.shared_plts_done && lock.take().is_some() {
                        log::info!("lint: Dialyzer is past the shared PLTs; lock let go");
                    }
                    let p = progress.clone();
                    let ok = this.update(cx, |this, cx| {
                        this.lint.dialyzer.progress = Some(p);
                        this.lint_push(cx);
                    });
                    if ok.is_err() {
                        return;
                    }
                } else {
                    // Queued → running shows in the toolbar.
                    let ok = this.update(cx, |this, cx| this.lint_push(cx));
                    if ok.is_err() {
                        return;
                    }
                }
                if over {
                    break;
                }
            }
            drop(lock);
            if !partial.is_empty() {
                progress.feed(&partial);
            }
            let h = handle.clone();
            let parsed = cx
                .background_executor()
                .spawn(async move { parse_result(tool, &h, &cwd, style, root.as_deref()) })
                .await;
            this.update(cx, |this, cx| {
                if tool == Tool::Dialyzer {
                    this.lint.dialyzer.progress = Some(progress);
                }
                this.lint_finished(tool, &handle, parsed, cx)
            })
            .ok();
        })
    }

    fn lint_finished(
        &mut self,
        tool: Tool,
        handle: &JobHandle,
        parsed: Parsed,
        cx: &mut Context<Self>,
    ) {
        let run = self.lint.run_mut(tool);
        if run.handle.as_ref().is_none_or(|h| h.id() != handle.id()) {
            return; // a newer run replaced it
        }
        run.handle = None;
        run.task = None;
        let elapsed = run.started.take().map(|t| t.elapsed()).unwrap_or_default();
        let scope = run.scope.take();
        let from_save = run.from_save;
        let secs = format_secs(elapsed);
        match parsed {
            Parsed::Cancelled => {
                run.last = Some("cancelled".into());
                run.failed = false;
            }
            Parsed::Failed(why, dep) => {
                log::warn!("lint: {} failed after {secs}: {why}", tool.label());
                run.last = Some(
                    match &dep {
                        Some((name, _)) => format!("failed: the dependency {name} did not compile"),
                        None => format!("failed: {why}"),
                    }
                    .into(),
                );
                run.failed = true;
                if let Some((name, words)) = &dep {
                    let msg = format!("{}: {words}", tool.label());
                    log::info!("lint: {} offers Rebuild {name}", tool.label());
                    self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                }
                let run = self.lint.run_mut(tool);
                run.rebuild = dep;
                if from_save {
                    // Its output is worth seeing: in the RUN dock, like an on-demand run.
                    let dep = self.lint.linters.get(tool).cloned();
                    if let Some(dep) = dep {
                        let h = handle.clone();
                        let title: SharedString = format!("{} (on save)", tool.label()).into();
                        let command: SharedString = format!("mix {}", tool.package()).into();
                        self.tests_ui
                            .dock
                            .update(cx, |d, cx| d.add_mix(h, title, command, dep.cwd, cx));
                    }
                }
            }
            Parsed::Issues { issues, style } => {
                let n = issues.len();
                let files = n_files(&issues);
                let progress = run.progress.clone();
                run.failed = false;
                run.last =
                    Some(summary(tool, n, scope.as_deref(), &secs, progress.as_ref()).into());
                if style.is_some() {
                    self.lint.style = style;
                }
                let what = scope.as_ref().map_or("project".to_owned(), |f| {
                    format!("{} saved file(s)", f.len())
                });
                // The only UI-thread work of a result: placing it in the editors and Problems.
                let t_ui = Instant::now();
                self.editors.update(cx, |e, cx| {
                    e.set_lint(Producer::of(tool), scope.as_deref(), issues, cx)
                });
                log::info!(
                    "lint: {} found {n} issue(s) in {files} file(s) in {secs} ({what}; \
                     {:.2} ms on the UI thread to apply)",
                    tool.label(),
                    t_ui.elapsed().as_secs_f64() * 1000.0
                );
                if n > 0 {
                    self.lint_want_docs(tool, cx);
                }
            }
        }
        if tool == Tool::Credo && from_save {
            if let Some(s) = &mut self.lint.sched {
                s.finished(Instant::now());
            }
            self.lint_poll(cx);
        }
        self.lint_push(cx);
    }

    /// Reads the tool's check documentation once per folder (off the UI thread).
    fn lint_want_docs(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let i = tool as usize;
        if self.lint.docs_asked[i] {
            return;
        }
        let (Some(model), Some(dep)) = (
            self.lint.model.clone(),
            self.lint.linters.get(tool).cloned(),
        ) else {
            return;
        };
        let Ok((token, toolchain)) = self.services.read(cx).mix_context() else {
            return;
        };
        self.lint.docs_asked[i] = true;
        let ebin = ide_hex::docs::ebin_dir(&model, tool.package(), &dep.mix_env);
        let task = cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let read = cx
                .background_executor()
                .spawn(async move {
                    let version = app_version(&ebin, tool.package());
                    let mut req = InstalledDocsRequest::new(ebin);
                    req.timeout = DOCS_TIMEOUT;
                    req.package = version.clone().map(|v| (tool.package().to_owned(), v));
                    let docs = ide_hex::docs::fetch_installed_docs(
                        &supervisor(),
                        &token,
                        &toolchain,
                        &req,
                    );
                    (docs, version)
                })
                .await;
            this.update(cx, |this, cx| {
                let (docs, version) = read;
                let mut next = LintDocs {
                    markdown: this.lint.docs.markdown.clone(),
                    links: this.lint.docs.links.clone(),
                    loaded: true,
                };
                match docs {
                    Ok(d) => {
                        let (md, links) = check_docs(tool, &d.modules, version.as_deref());
                        log::info!(
                            "lint: {} check docs: {} module(s) in {:.0} ms",
                            tool.label(),
                            md.len(),
                            t0.elapsed().as_secs_f64() * 1000.0
                        );
                        next.markdown.extend(md);
                        next.links.extend(links);
                    }
                    Err(e) => log::warn!("lint: {} check docs: {e}", tool.label()),
                }
                let docs = Rc::new(next);
                this.lint.docs = docs.clone();
                this.lsp_ui
                    .problems
                    .update(cx, |p, cx| p.set_docs(docs.clone(), cx));
                this.editors.update(cx, |e, cx| e.set_lint_docs(docs, cx));
            })
            .ok();
        });
        self.lint.docs_tasks.push(task);
    }

    /// Pushes both tools' state to the Problems toolbar and the status bar.
    pub(super) fn lint_push(&mut self, cx: &mut Context<Self>) {
        let blocked: Option<SharedString> = self.services.read(cx).mix_context().err();
        let credo = self.lint_state(Tool::Credo, blocked.clone());
        let dialyzer = self.lint_state(Tool::Dialyzer, blocked);
        let status = [(Tool::Dialyzer, &dialyzer), (Tool::Credo, &credo)]
            .into_iter()
            .find_map(|(t, s)| {
                s.running
                    .as_ref()
                    .map(|r| (format!("{}: {r}", t.label()).into(), WarmTone::Busy))
            })
            .or_else(|| {
                [(Tool::Dialyzer, &dialyzer), (Tool::Credo, &credo)]
                    .into_iter()
                    .find_map(|(t, s)| {
                        (s.failed)
                            .then_some(s.last.as_ref())
                            .flatten()
                            .map(|l| (format!("{} {l}", t.label()).into(), WarmTone::Warning))
                    })
            });
        self.status.update(cx, |s, cx| s.set_lint(status, cx));
        self.lsp_ui
            .problems
            .update(cx, |p, cx| p.set_tools(credo, dialyzer, cx));
    }

    fn lint_state(&self, tool: Tool, blocked: Option<SharedString>) -> ToolState {
        let run = self.lint.run(tool);
        let running = run.handle.as_ref().map(|h| -> SharedString {
            if let Some(JobState::Queued { .. } | JobState::WaitingForMix { .. }) = h.state() {
                return "queued…".into();
            }
            if let Some(dep) = &run.rebuilding {
                return format!("rebuilding {dep}…").into();
            }
            match tool {
                Tool::Credo => match &run.scope {
                    Some(f) if f.len() == 1 => "checking the saved file…".into(),
                    Some(f) => format!("checking {} saved files…", f.len()).into(),
                    None => "checking the project…".into(),
                },
                Tool::Dialyzer => run
                    .progress
                    .as_ref()
                    .map(|p| p.text())
                    .unwrap_or_else(|| "starting…".to_owned())
                    .into(),
            }
        });
        let running = running.or_else(|| {
            run.waiting.as_ref().map(|_| -> SharedString {
                if run.waiting_shown {
                    "waiting for another run to finish the shared PLTs…".into()
                } else {
                    "starting…".into()
                }
            })
        });
        ToolState {
            available: self.lint.linters.get(tool).is_some(),
            running,
            last: run.last.clone(),
            failed: run.failed,
            blocked,
            rebuild: run
                .rebuild
                .as_ref()
                .map(|(d, w)| (d.clone().into(), w.clone().into())),
        }
    }
}

/// The result of a finished run (blocking: file reads; on the background executor).
fn parse_result(
    tool: Tool,
    h: &JobHandle,
    cwd: &Path,
    style: Option<CommentStyle>,
    root: Option<&Path>,
) -> Parsed {
    let outcome = match h.state() {
        Some(JobState::Finished(o)) => o,
        _ => return Parsed::Failed("the run ended without a result".into(), None),
    };
    match &outcome {
        Outcome::Cancelled { .. } => return Parsed::Cancelled,
        Outcome::Revoked { .. } => return Parsed::Failed("trust was revoked".into(), None),
        Outcome::FailedToSpawn { message, .. } => {
            return Parsed::Failed(format!("could not start mix: {message}"), None);
        }
        Outcome::Completed { .. } => {}
    }
    let stream = |s| h.stream_output(s, 0).map(|o| o.bytes).unwrap_or_default();
    let (stdout, stderr) = (stream(Stream::Stdout), stream(Stream::Stderr));
    // Mix could not compile a dependency (ADR 1001): which, and what the files show.
    let dep_failed = || {
        let name = deps_build::failed_dependency(&String::from_utf8_lossy(&stderr))
            .or_else(|| deps_build::failed_dependency(&String::from_utf8_lossy(&stdout)))?;
        let state = root.map_or(deps_build::BuildState::Unknown, |r| {
            deps_build::inspect(r, &name)
        });
        let words = deps_build::explain(&name, &state);
        Some((name, words))
    };
    let mut issues = match tool {
        Tool::Credo => match credo::parse(&stdout, cwd) {
            Ok(i) => i,
            Err(e) => {
                return Parsed::Failed(
                    last_line(&stderr, &stdout).unwrap_or_else(|| e.to_string()),
                    dep_failed(),
                );
            }
        },
        Tool::Dialyzer => {
            let out = String::from_utf8_lossy(&stdout);
            let mut p = dialyzer::Progress::default();
            out.lines().for_each(|l| p.feed(l));
            if !matches!(p.phase, dialyzer::Phase::Done { .. }) && !outcome.success() {
                return Parsed::Failed(
                    dialyzer::failure(&String::from_utf8_lossy(&stderr))
                        .or_else(|| last_line(&stderr, &stdout))
                        .unwrap_or_else(|| "Dialyzer did not finish".into()),
                    dep_failed(),
                );
            }
            dialyzer::parse(&String::from_utf8_lossy(&stderr), cwd)
        }
    };
    let learned = match (tool, style, root) {
        (Tool::Credo, None, Some(root)) => Some(detect_style(root)),
        _ => None,
    };
    let style_now = style.or(learned).unwrap_or_default();
    resolve(&mut issues, &style_now, |p| std::fs::read_to_string(p).ok());
    Parsed::Issues {
        issues,
        style: learned,
    }
}

/// The last non-blank line of `a`, else of `b` (a failure's one-line reason).
fn last_line(a: &[u8], b: &[u8]) -> Option<String> {
    [a, b].into_iter().find_map(|s| {
        String::from_utf8_lossy(s)
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.chars().take(200).collect())
    })
}

/// How the project writes Credo's disable comments: learned from its sources that have
/// one (`lib/`, `test/`, `apps/`, `config/`; at most [`STYLE_FILES`] files read).
fn detect_style(root: &Path) -> CommentStyle {
    let mut texts = Vec::new();
    let mut seen = 0usize;
    let mut stack: Vec<PathBuf> = ["lib", "test", "apps", "config"]
        .iter()
        .map(|d| root.join(d))
        .collect();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "deps" || name == "_build" || name == "node_modules"
            {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() && (name.ends_with(".ex") || name.ends_with(".exs")) {
                seen += 1;
                if seen > STYLE_FILES {
                    return CommentStyle::detect(texts.iter().map(String::as_str));
                }
                if let Ok(t) = std::fs::read_to_string(&p)
                    && t.contains("credo:disable")
                {
                    texts.push(t);
                }
            }
        }
    }
    CommentStyle::detect(texts.iter().map(String::as_str))
}

/// The installed version of `app` from its `.app` file (`{vsn,"1.7.19"}`), for versioned
/// HexDocs links.
fn app_version(ebin: &Path, app: &str) -> Option<String> {
    let text = std::fs::read_to_string(ebin.join(format!("{app}.app"))).ok()?;
    let at = text.find("{vsn,")? + 5;
    let rest = text[at..].trim_start().strip_prefix('"')?;
    let v = &rest[..rest.find('"')?];
    (!v.is_empty() && v.len() < 64).then(|| v.to_owned())
}

/// Each check's explanation (Markdown) and HexDocs page, by module.
fn check_docs(
    tool: Tool,
    modules: &[ide_hex::docs::ModuleDocs],
    version: Option<&str>,
) -> (HashMap<String, SharedString>, HashMap<String, String>) {
    let prefix = match tool {
        Tool::Credo => "Credo.Check.",
        Tool::Dialyzer => "Dialyxir.Warnings.",
    };
    let root = ide_hex::docs::hexdocs_url(tool.package(), version);
    let mut md = HashMap::new();
    let mut links = HashMap::new();
    for m in modules {
        let name = m.module.strip_prefix("Elixir.").unwrap_or(&m.module);
        if !name.starts_with(prefix) {
            continue;
        }
        links.insert(
            name.to_owned(),
            ide_hex::docs::module_docs_url(&root, name, Anchor::Module),
        );
        if let DocText::Markdown(doc) = &m.moduledoc {
            let text = match tool {
                Tool::Credo => explanation(doc),
                Tool::Dialyzer => doc.to_markdown(),
            };
            if !text.trim().is_empty() {
                md.insert(name.to_owned(), demote_headings(&text).into());
            }
        }
    }
    (md, links)
}

/// The `## Explanation` section of a Credo check's moduledoc (Credo writes the check's
/// `explanations: [check: …]` there), without its heading; the whole doc when it has no
/// such section.
pub(crate) fn explanation(doc: &SanitizedDoc) -> String {
    let heading_text = |b: &Block| match b {
        Block::Heading { level, .. } => Some((
            *level,
            SanitizedDoc {
                blocks: vec![b.clone()],
                ..SanitizedDoc::default()
            }
            .plain_text(),
        )),
        _ => None,
    };
    let start = doc.blocks.iter().position(|b| {
        heading_text(b).is_some_and(|(_, t)| t.trim().eq_ignore_ascii_case("explanation"))
    });
    let Some(start) = start else {
        return doc.to_markdown();
    };
    let level = heading_text(&doc.blocks[start]).map_or(2, |(l, _)| l);
    let body: Vec<Block> = doc.blocks[start + 1..]
        .iter()
        .take_while(|b| heading_text(b).is_none_or(|(l, _)| l > level))
        .cloned()
        .collect();
    SanitizedDoc {
        blocks: body,
        ..SanitizedDoc::default()
    }
    .to_markdown()
}

/// The docs' headings as bold lines: in a popover or a 400 px pane, a check's "## Example"
/// should not be the largest text (code fences are left alone).
fn demote_headings(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut fence = false;
    for line in md.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        }
        match t.trim_start_matches('#') {
            rest if !fence && t.starts_with('#') && rest.starts_with(' ') => {
                out.push_str("**");
                out.push_str(rest.trim());
                out.push_str("**");
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

fn n_files(issues: &[Issue]) -> usize {
    let mut paths: Vec<&Path> = issues.iter().map(|i| i.path.as_path()).collect();
    paths.sort();
    paths.dedup();
    paths.len()
}

fn format_secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 10.0 {
        format!("{s:.1} s")
    } else if s < 60.0 {
        format!("{s:.0} s")
    } else {
        format!("{}m {:02}s", d.as_secs() / 60, d.as_secs() % 60)
    }
}

/// The toolbar's line after a run.
fn summary(
    tool: Tool,
    n: usize,
    scope: Option<&[PathBuf]>,
    secs: &str,
    progress: Option<&dialyzer::Progress>,
) -> String {
    let noun = match tool {
        Tool::Credo => "issue",
        Tool::Dialyzer => "warning",
    };
    let count = match n {
        0 => format!("no {noun}s"),
        1 => format!("1 {noun}"),
        n => format!("{n} {noun}s"),
    };
    let what = match scope {
        Some([_]) => " in the saved file".to_owned(),
        Some(f) => format!(" in {} saved files", f.len()),
        None => String::new(),
    };
    let plt = match progress {
        Some(p) if !p.built.is_empty() => {
            let total: Duration = p.built.iter().map(|(_, d)| *d).sum();
            format!(" · PLT built in {}", format_secs(total))
        }
        Some(p) if p.plt_up_to_date => " · PLT cached".to_owned(),
        _ => String::new(),
    };
    format!("{count}{what} · {secs}{plt}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use ide_hex::docs::sanitize;
    use ide_mix::lint::Tool;

    use super::{app_version, demote_headings, explanation, format_secs, summary};

    #[test]
    fn doc_headings_become_bold_lines_outside_code() {
        let md = demote_headings("Text.\n\n## Example\n\n```elixir\n# a comment\n```\n#hashtag\n");
        assert_eq!(
            md,
            "Text.\n\n**Example**\n\n```elixir\n# a comment\n```\n#hashtag\n"
        );
    }

    #[test]
    fn credo_explanation_is_its_own_section() {
        let doc = sanitize(
            "This check has a base priority of `high`.\n\n## Explanation\n\nWhile calls to IO.inspect might appear…\n\n```elixir\nx |> IO.inspect()\n```\n\n## Check-Specific Parameters\n\nThere are no specific parameters.\n",
            None,
        );
        let md = explanation(&doc);
        // to_markdown escapes punctuation (`IO\.inspect`) outside code.
        assert!(md.starts_with("While calls to IO\\.inspect"), "{md}");
        assert!(md.contains("x |> IO.inspect()"));
        assert!(
            !md.contains("Explanation")
                && !md.contains("Parameters")
                && !md.contains("base priority")
        );
        let plain = sanitize("Only a paragraph.", None);
        assert_eq!(explanation(&plain).trim(), "Only a paragraph\\.");
    }

    #[test]
    fn summaries_say_what_was_checked() {
        let one = [PathBuf::from("/p/lib/a.ex")];
        assert_eq!(
            summary(Tool::Credo, 0, Some(&one), "0.5 s", None),
            "no issues in the saved file · 0.5 s"
        );
        assert_eq!(
            summary(Tool::Credo, 3, None, "1.2 s", None),
            "3 issues · 1.2 s"
        );
        let p = ide_mix::lint::dialyzer::Progress {
            plt_up_to_date: true,
            ..Default::default()
        };
        assert_eq!(
            summary(Tool::Dialyzer, 1, None, "2.0 s", Some(&p)),
            "1 warning · 2.0 s · PLT cached"
        );
        assert_eq!(format_secs(Duration::from_secs(220)), "3m 40s");
        assert_eq!(format_secs(Duration::from_millis(540)), "0.5 s");
    }

    #[test]
    fn app_version_reads_the_app_file() {
        let dir = std::env::temp_dir().join(format!("c22-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("credo.app"),
            "{application,credo,\n [{modules,[]},{vsn,\"1.7.19\"}]}.\n",
        )
        .unwrap();
        assert_eq!(app_version(&dir, "credo").as_deref(), Some("1.7.19"));
        assert_eq!(app_version(&dir, "dialyxir"), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
