//! The workspace side of Phoenix and Ecto (C-23; ADRs 0898, 0900, 0904–0906).
//!
//! - **Facts.** Built off the UI thread after the folder's first index publish and again,
//!   debounced, when an Elixir source, a template, `mix.lock` or a config file changes
//!   ([`FrameworkFacts::build`] reuses unchanged files). The new snapshot replaces the
//!   shared handle in one pointer swap; the editors then re-check open HEEx files.
//! - **Rows** for the view are built on the background executor ([`model`]).
//! - **Mix.** `mix phx.routes` and the migration commands run only on a user action, as
//!   user jobs through the job queue (an untrusted folder has no token: G9), with
//!   `MIX_ENV=dev`, and are listed in the RUN dock. A command that changes the database is
//!   confirmed first in a dialog that shows the exact command. After a migrate or rollback
//!   the status is read again.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::*;
use ide_index::framework::FrameworkFacts;
use ide_mix::jobs::{JobHandle, JobState, Origin, Outcome, Stream};
use ide_mix::phoenix::{
    MigrationCommand, MixRoute, RepoStatus, migrations_failure, parse_migrations, parse_routes,
    project_dir, routes_request,
};

use super::{Aux, Workspace};
use crate::design::TypeScale as _;
use crate::exunit_ui::dock::mix_command;
use crate::phoenix_ui::model::{self, Place};
use crate::phoenix_ui::{self as phx, MixState, PhoenixEvent, PhoenixView, Tab};
use crate::services::job_queue;
use crate::windex;

/// A burst of saves becomes one rebuild.
const DEBOUNCE: Duration = Duration::from_millis(150);
/// How often a running Mix job is looked at.
const TICK: Duration = Duration::from_millis(200);

/// What the workspace keeps for Phoenix and Ecto.
#[derive(Default)]
pub(super) struct PhoenixUi {
    /// Shared with the editors.
    pub facts: phx::Facts,
    view: Option<(Entity<PhoenixView>, Subscription)>,
    build: Option<Task<()>>,
    /// Files changed while a build ran: build again when it ends.
    again: bool,
    debounce: Option<Task<()>>,
    models: Option<Task<()>>,
    mix_routes: Option<Arc<Vec<MixRoute>>>,
    status: Option<Arc<Vec<RepoStatus>>>,
    routes_job: Option<(JobHandle, Task<()>)>,
    migration_job: Option<(JobHandle, Task<()>)>,
    /// The demo driver ran for this folder.
    driver_started: bool,
}

/// What a finished job left.
struct Finished {
    stdout: String,
    stderr: String,
    success: bool,
}

fn finished(h: &JobHandle) -> Result<Finished, String> {
    let outcome = match h.state() {
        Some(JobState::Finished(o)) => o,
        _ => return Err("the run ended without a result".into()),
    };
    match &outcome {
        Outcome::Cancelled { .. } => return Err("cancelled".into()),
        Outcome::Revoked { .. } => return Err("trust was revoked".into()),
        Outcome::FailedToSpawn { message, .. } => {
            return Err(format!("could not start mix: {message}"));
        }
        Outcome::Completed { .. } => {}
    }
    let stream = |s| h.stream_output(s, 0).map(|o| o.bytes).unwrap_or_default();
    Ok(Finished {
        stdout: String::from_utf8_lossy(&stream(Stream::Stdout)).into_owned(),
        stderr: String::from_utf8_lossy(&stream(Stream::Stderr)).into_owned(),
        success: outcome.success(),
    })
}

/// The last non-blank line of the output (a failure's one-line reason).
fn last_line(f: &Finished) -> String {
    [&f.stderr, &f.stdout]
        .into_iter()
        .find_map(|s| {
            s.lines()
                .rev()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(|l| l.chars().take(200).collect())
        })
        .unwrap_or_else(|| "mix exited with an error".into())
}

/// Whether a changed path can change the facts.
fn relevant(root: &Path, p: &Path) -> bool {
    let Ok(rel) = p.strip_prefix(root) else {
        return false;
    };
    let first = rel.components().next().map(|c| c.as_os_str());
    if first.is_some_and(|c| c == "_build" || c == ".git" || c == "node_modules") {
        return false;
    }
    match p.extension().and_then(|e| e.to_str()) {
        Some("ex" | "exs" | "heex") => true,
        Some("lock") => p.file_name().is_some_and(|n| n == "mix.lock"),
        _ => false,
    }
}

impl Workspace {
    /// A new folder: forget the previous folder's facts, rows and Mix results.
    pub(super) fn phoenix_reset(&mut self) {
        let facts = self.phoenix.facts.clone();
        facts.replace(None);
        self.phoenix = PhoenixUi {
            facts,
            ..PhoenixUi::default()
        };
    }

    /// The workspace index published: the first time, build the facts; later, the rows
    /// (actions may have moved).
    pub(super) fn phoenix_index_published(&mut self, cx: &mut Context<Self>) {
        if phx::current(&self.phoenix.facts).is_none() && self.phoenix.build.is_none() {
            self.phoenix_rebuild(cx);
        } else {
            self.phoenix_models(cx);
        }
    }

    /// Files changed on disk: rebuild (debounced) when one can change the facts.
    pub(super) fn phoenix_disk_changed(
        &mut self,
        batch: &ide_fs::watch::FsBatch,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if phx::current(&self.phoenix.facts).is_none() && self.phoenix.build.is_none() {
            return; // the first build has not started: it will read them
        }
        let hit = !batch.rescan.is_empty()
            || batch
                .changes
                .iter()
                .any(|c| c.paths().into_iter().any(|p| relevant(&root, p)));
        if !hit {
            return;
        }
        self.phoenix.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| {
                this.phoenix.debounce = None;
                this.phoenix_rebuild(cx)
            })
            .ok();
        }));
    }

    fn phoenix_rebuild(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.phoenix.build.is_some() {
            self.phoenix.again = true;
            return;
        }
        let prev = phx::current(&self.phoenix.facts);
        self.phoenix.build = Some(cx.spawn(async move |this, cx| {
            let r = root.clone();
            let facts = cx
                .background_executor()
                .spawn(async move { Arc::new(FrameworkFacts::build(&r, prev.as_deref())) })
                .await;
            this.update(cx, |this, cx| {
                this.phoenix.build = None;
                if this.root.as_ref() != Some(&root) {
                    return;
                }
                let s = facts.stats;
                log::info!(
                    "framework: {} files, {} read, {} parsed, {} reused in {:.2} ms \
                     (phoenix {}, live_view {}, ecto {})",
                    s.files,
                    s.read,
                    s.parsed,
                    s.reused,
                    s.micros as f64 / 1000.0,
                    facts.adapters.phoenix,
                    facts.adapters.live_view,
                    facts.adapters.ecto
                );
                let old = this.phoenix.facts.replace(Some(facts));
                if let Some(old) = old {
                    cx.background_executor()
                        .spawn(async move { drop(old) })
                        .detach();
                }
                this.editors.update(cx, |e, cx| e.heex_check_all(cx));
                this.phoenix_models(cx);
                this.phoenix_driver_start(cx);
                if std::mem::take(&mut this.phoenix.again) {
                    this.phoenix_rebuild(cx);
                }
            })
            .ok();
        }));
    }

    /// Rebuilds the view's rows off the UI thread (when it exists).
    fn phoenix_models(&mut self, cx: &mut Context<Self>) {
        let Some((view, _)) = &self.phoenix.view else {
            return;
        };
        let Some(facts) = phx::current(&self.phoenix.facts) else {
            return;
        };
        let view = view.clone();
        let index = windex::current(&self.index.handle);
        let mix = self.phoenix.mix_routes.clone();
        let status = self.phoenix.status.clone();
        self.phoenix.models = Some(cx.spawn(async move |this, cx| {
            let f = facts.clone();
            let (routes, schemas, migrations) = cx
                .background_executor()
                .spawn(async move {
                    let routes = model::routes(
                        &f,
                        index.as_ref().map(|p| &p.table),
                        mix.as_deref().map(Vec::as_slice),
                    );
                    let schemas = model::schemas(&f);
                    let migrations = model::migrations(&f, status.as_deref().map(Vec::as_slice));
                    (Arc::new(routes), Arc::new(schemas), Arc::new(migrations))
                })
                .await;
            view.update(cx, |v, cx| {
                v.set_models(facts.adapters, routes, schemas, migrations, cx)
            });
            this.update(cx, |this, _| this.phoenix.models = None).ok();
        }));
    }

    /// Trust or the toolchain changed: what the view says about running Mix.
    pub(super) fn phoenix_runnable_changed(&mut self, cx: &mut Context<Self>) {
        let Some((view, _)) = &self.phoenix.view else {
            return;
        };
        let trusted = self.trust_ui.trusted;
        let blocked = self.services.read(cx).mix_context().err();
        view.update(cx, |v, cx| v.set_trust(trusted, blocked, cx));
    }

    /// Show Routes / Schemas / Migrations: the view in the editor area at `tab`.
    pub(super) fn phoenix_open(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.status.update(cx, |s, cx| {
                s.notice("Open a Phoenix project first".into(), cx)
            });
            return;
        };
        let view = match &self.phoenix.view {
            Some((v, _)) => v.clone(),
            None => {
                let view = cx.new(|cx| PhoenixView::new(root, window, cx));
                let sub =
                    cx.subscribe_in(&view, window, |this, _, ev: &PhoenixEvent, window, cx| {
                        this.phoenix_event(ev, window, cx)
                    });
                self.phoenix.view = Some((view.clone(), sub));
                self.phoenix_runnable_changed(cx);
                self.phoenix_models(cx);
                if phx::current(&self.phoenix.facts).is_none() {
                    self.phoenix_rebuild(cx);
                }
                view
            }
        };
        view.update(cx, |v, cx| v.set_tab(tab, cx));
        // Migrations: read the status once per folder when it can run (it changes nothing).
        if tab == Tab::Migrations
            && self.phoenix.status.is_none()
            && self.phoenix.migration_job.is_none()
            && self.services.read(cx).mix_context().is_ok()
            && phx::current(&self.phoenix.facts).is_some_and(|f| f.adapters.ecto_sql)
        {
            self.phoenix_run_migration(MigrationCommand::Status, cx);
        }
        let focus = view.focus_handle(cx);
        self.aux = Some(Aux::Phoenix { view });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn phoenix_event(&mut self, ev: &PhoenixEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PhoenixEvent::Close => self.close_aux(window, cx),
            PhoenixEvent::Open(p) => self.phoenix_goto(p.clone(), window, cx),
            PhoenixEvent::FindUses(path) => self.phoenix_find_uses(path, cx),
            PhoenixEvent::CheckRoutes => self.phoenix_check_routes(cx),
            PhoenixEvent::Migration(cmd) => self.phoenix_migration(cmd.clone(), window, cx),
            PhoenixEvent::NewMigration => self.open_generate(
                Some(ide_mix::generators::Generator::Migration),
                None,
                window,
                cx,
            ),
            PhoenixEvent::Trust => {
                window.dispatch_action(Box::new(crate::actions::TrustFolder), cx)
            }
        }
    }

    fn phoenix_goto(&mut self, p: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(p.path, Some(p.line), window, cx);
    }

    /// The `~p` uses of a route's path, in REFERENCES.
    fn phoenix_find_uses(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(facts) = phx::current(&self.phoenix.facts) else {
            return;
        };
        let locs: Vec<ide_lsp::Location> = facts
            .uses_of_path(path)
            .into_iter()
            .map(|(f, u)| {
                let start = ide_lsp::TextPos::new(u.at.line, u.at.col);
                let len = u.bytes.1.saturating_sub(u.bytes.0);
                let end = ide_lsp::TextPos::new(u.at.line, u.at.col + len);
                ide_lsp::Location {
                    path: f.path.clone(),
                    range: ide_lsp::TextRange { start, end },
                }
            })
            .collect();
        let mut title = String::from("~p\"");
        title.push_str(path);
        title.push('"');
        self.show_references(title.into(), &locs, cx);
    }

    fn phoenix_view(&self) -> Option<Entity<PhoenixView>> {
        self.phoenix.view.as_ref().map(|(v, _)| v.clone())
    }

    /// Runs `mix phx.routes` and compares.
    pub(super) fn phoenix_check_routes(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(facts)) = (self.root.clone(), phx::current(&self.phoenix.facts))
        else {
            return;
        };
        if self.phoenix.routes_job.is_some() {
            return;
        }
        let view = self.phoenix_view();
        let set = |s: MixState, cx: &mut Context<Self>| {
            if let Some(v) = &view {
                v.update(cx, |v, cx| v.set_routes_mix(s, cx));
            }
        };
        let (token, toolchain) = match self.services.read(cx).mix_context() {
            Ok(c) => c,
            Err(why) => return set(MixState::Failed(why), cx),
        };
        let dir = facts
            .routers()
            .first()
            .map_or(root.clone(), |(f, _)| project_dir(&root, &f.path));
        let req = routes_request(&root, &dir).origin(Origin::User);
        let command: SharedString = mix_command(&req.kind, &[]).into();
        match job_queue().submit(&token, &toolchain, req) {
            Ok(handle) => {
                log::info!("phoenix: mix phx.routes queued as {}", handle.id());
                let h = handle.clone();
                let c = command.clone();
                let cwd = dir.clone();
                self.tests_ui
                    .dock
                    .update(cx, |d, cx| d.add_mix(h, "Routes".into(), c, cwd, cx));
                set(MixState::Running(command), cx);
                let task = self.phoenix_watch(handle.clone(), cx, |this, r, cx| {
                    this.phoenix_routes_done(r, cx)
                });
                self.phoenix.routes_job = Some((handle, task));
            }
            Err(e) => set(MixState::Failed(format!("Could not start: {e}").into()), cx),
        }
    }

    /// Follows a job to its end, then hands its output to `done` (read off the UI thread).
    fn phoenix_watch(
        &mut self,
        handle: JobHandle,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Finished, String>, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if !matches!(
                    handle.state(),
                    Some(
                        JobState::Queued { .. }
                            | JobState::Running { .. }
                            | JobState::WaitingForMix { .. }
                    )
                ) {
                    break;
                }
            }
            let h = handle.clone();
            let r = cx
                .background_executor()
                .spawn(async move { finished(&h) })
                .await;
            this.update(cx, |this, cx| done(this, r, cx)).ok();
        })
    }

    fn phoenix_routes_done(&mut self, r: Result<Finished, String>, cx: &mut Context<Self>) {
        self.phoenix.routes_job = None;
        let state = match r {
            Err(why) => MixState::Failed(why.into()),
            Ok(f) => {
                let routes = parse_routes(&f.stdout);
                if !f.success || routes.is_empty() {
                    MixState::Failed(last_line(&f).into())
                } else {
                    let n = routes.len();
                    self.phoenix.mix_routes = Some(Arc::new(routes));
                    let c = phx::current(&self.phoenix.facts).map(|facts| {
                        let statics: Vec<&ide_index::framework::Route> = facts
                            .routers()
                            .into_iter()
                            .flat_map(|(_, r)| r.routes.iter())
                            .chain(facts.sockets().into_iter().map(|(_, s)| s))
                            .collect();
                        let m = self
                            .phoenix
                            .mix_routes
                            .as_deref()
                            .map_or(&[][..], Vec::as_slice);
                        ide_mix::phoenix::compare(&statics, m)
                    });
                    log::info!(
                        "phoenix: mix phx.routes printed {n} routes; {}",
                        c.as_ref().map_or("no facts".to_owned(), |c| format!(
                            "{} matched, {} only static, {} only mix, {} from macros, {} not in dev",
                            c.matched.len(),
                            c.only_static.len(),
                            c.only_mix.len(),
                            c.from_macro.len(),
                            c.not_in_dev.len()
                        ))
                    );
                    match c {
                        Some(c) if c.agrees() => MixState::Agrees(
                            format!(
                                "Matches mix phx.routes ({n} route{})",
                                if n == 1 { "" } else { "s" }
                            )
                            .into(),
                        ),
                        Some(c) => MixState::Differs(
                            format!(
                                "{} differ from mix phx.routes",
                                c.only_static.len() + c.only_mix.len()
                            )
                            .into(),
                        ),
                        None => MixState::Agrees(format!("mix phx.routes printed {n}").into()),
                    }
                }
            }
        };
        if let Some(v) = self.phoenix_view() {
            v.update(cx, |v, cx| v.set_routes_mix(state, cx));
        }
        self.phoenix_models(cx);
    }

    /// A migration command: the status runs at once; the others after a confirmation
    /// that shows the exact command.
    pub(super) fn phoenix_migration(
        &mut self,
        cmd: MigrationCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(why) = self.services.read(cx).mix_context() {
            if let Some(v) = self.phoenix_view() {
                v.update(cx, |v, cx| v.set_migrations_mix(MixState::Failed(why), cx));
            } else {
                self.status.update(cx, |s, cx| s.notice(why, cx));
            }
            return;
        }
        if !cmd.changes_database() {
            self.phoenix_run_migration(cmd, cx);
            return;
        }
        self.phoenix_confirm(cmd, window, cx);
    }

    /// The Mix project the migrations belong to.
    fn phoenix_ecto_dir(&self, root: &Path) -> PathBuf {
        phx::current(&self.phoenix.facts)
            .and_then(|f| {
                f.migrations()
                    .first()
                    .map(|(file, _)| project_dir(root, &file.path))
            })
            .unwrap_or_else(|| root.to_path_buf())
    }

    /// What the command will do, from the last status.
    fn phoenix_effect(&self, cmd: &MigrationCommand) -> String {
        let Some(status) = &self.phoenix.status else {
            return "The status is not known yet (Refresh Status reads it).".into();
        };
        let all: Vec<_> = status.iter().flat_map(|r| r.migrations.iter()).collect();
        match cmd {
            MigrationCommand::RollbackOne => {
                match all.iter().filter(|m| m.up).max_by_key(|m| m.version) {
                    Some(m) => format!(
                        "It reverts the last migration run on the dev database: {} ({}).",
                        m.name, m.version
                    ),
                    None => "No migration is up: there is nothing to roll back.".into(),
                }
            }
            MigrationCommand::Migrate => {
                let down: Vec<String> = all
                    .iter()
                    .filter(|m| !m.up)
                    .map(|m| format!("{} ({})", m.name, m.version))
                    .collect();
                if down.is_empty() {
                    "Every migration is up: there is nothing to run.".into()
                } else {
                    format!(
                        "It runs {} pending migration{} on the dev database: {}.",
                        down.len(),
                        if down.len() == 1 { "" } else { "s" },
                        down.join(", ")
                    )
                }
            }
            MigrationCommand::Status => String::new(),
        }
    }

    fn phoenix_confirm(
        &mut self,
        cmd: MigrationCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let dir = self.phoenix_ecto_dir(&root);
        let shown_dir = match dir.strip_prefix(&root) {
            Ok(r) if r.as_os_str().is_empty() => "the project folder".to_owned(),
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => dir.to_string_lossy().into_owned(),
        };
        let (title, ok, danger) = match cmd {
            MigrationCommand::RollbackOne => ("Roll Back One Migration?", "Roll Back", true),
            _ => ("Run Pending Migrations?", "Migrate", false),
        };
        let effect = self.phoenix_effect(&cmd);
        let command = cmd.display();
        let this = cx.entity().downgrade();
        log::info!("phoenix: confirm {command}");
        crate::journey::shown("confirm", &format!("{title} | {command} | {effect}"));
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let p = *crate::design::colors(cx);
            let mono = cx.theme().mono_font_family.clone();
            let (this, cmd) = (this.clone(), cmd.clone());
            let ok_button = Button::new("phx-confirm-ok").label(ok);
            let ok_button = if danger {
                ok_button.danger()
            } else {
                ok_button.primary()
            };
            dialog
                .title(title)
                .w(crate::design::size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(crate::design::space::S2)
                        .text_ui()
                        .child(format!("Iridis runs this command in {shown_dir}:"))
                        .child(
                            div()
                                .px(crate::design::space::S3)
                                .py(crate::design::space::S2)
                                .rounded(crate::design::radius::MD)
                                .bg(p.inset)
                                .border_1()
                                .border_color(p.border)
                                .font_family(mono)
                                .text_color(p.text)
                                .child(command.clone()),
                        )
                        .child(effect.clone())
                        .child(div().text_color(p.text_muted).child(if danger {
                            "Rolling back can drop tables and columns and the data in them."
                        } else {
                            "Its output appears in the RUN dock; the status is read again after it."
                        })),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("phx-confirm-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(ok_button.on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let cmd = cmd.clone();
                            this.update(cx, |this, cx| this.phoenix_run_migration(cmd, cx))
                                .ok();
                        })),
                )
        });
    }

    fn phoenix_run_migration(&mut self, cmd: MigrationCommand, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.phoenix.migration_job.is_some() {
            return;
        }
        let view = self.phoenix_view();
        let set = |s: MixState, cx: &mut Context<Self>| {
            if let Some(v) = &view {
                v.update(cx, |v, cx| v.set_migrations_mix(s, cx));
            }
        };
        let (token, toolchain) = match self.services.read(cx).mix_context() {
            Ok(c) => c,
            Err(why) => return set(MixState::Failed(why), cx),
        };
        let dir = self.phoenix_ecto_dir(&root);
        let req = cmd.request(&root, &dir).origin(Origin::User);
        let command: SharedString = cmd.display().into();
        match job_queue().submit(&token, &toolchain, req) {
            Ok(handle) => {
                log::info!("phoenix: {command} queued as {}", handle.id());
                let h = handle.clone();
                let title: SharedString = match cmd {
                    MigrationCommand::Status => "Migration Status",
                    MigrationCommand::Migrate => "Migrate",
                    MigrationCommand::RollbackOne => "Roll Back",
                }
                .into();
                let c = command.clone();
                self.tests_ui
                    .dock
                    .update(cx, |d, cx| d.add_mix(h, title, c, dir, cx));
                set(MixState::Running(command), cx);
                let task = self.phoenix_watch(handle.clone(), cx, move |this, r, cx| {
                    this.phoenix_migration_done(cmd, r, cx)
                });
                self.phoenix.migration_job = Some((handle, task));
            }
            Err(e) => set(MixState::Failed(format!("Could not start: {e}").into()), cx),
        }
    }

    fn phoenix_migration_done(
        &mut self,
        cmd: MigrationCommand,
        r: Result<Finished, String>,
        cx: &mut Context<Self>,
    ) {
        self.phoenix.migration_job = None;
        let state = match (&cmd, r) {
            (_, Err(why)) => MixState::Failed(why.into()),
            (MigrationCommand::Status, Ok(f)) => {
                let repos = parse_migrations(&f.stdout);
                if repos.is_empty() || !f.success {
                    let all = format!("{}\n{}", f.stdout, f.stderr);
                    MixState::Failed(
                        migrations_failure(&all)
                            .map(str::to_owned)
                            .unwrap_or_else(|| last_line(&f))
                            .into(),
                    )
                } else {
                    let n: usize = repos.iter().map(|r| r.migrations.len()).sum();
                    let down = repos
                        .iter()
                        .flat_map(|r| r.migrations.iter())
                        .filter(|m| !m.up)
                        .count();
                    let names: Vec<&str> = repos.iter().map(|r| r.repo.as_str()).collect();
                    log::info!(
                        "phoenix: mix ecto.migrations: {n} migrations, {down} down ({})",
                        names.join(", ")
                    );
                    let mut text = format!("{} · {n} migrations, ", names.join(", "));
                    if down == 0 {
                        text.push_str("all up");
                    } else {
                        text.push_str(&format!("{down} down"));
                    }
                    text.push_str(" (mix ecto.migrations)");
                    self.phoenix.status = Some(Arc::new(repos));
                    MixState::Agrees(text.into())
                }
            }
            (_, Ok(f)) => {
                log::info!(
                    "phoenix: {} {}",
                    cmd.display(),
                    if f.success { "succeeded" } else { "failed" }
                );
                if f.success {
                    // Read the status again (the job above is over: the slot is free).
                    if let Some(v) = self.phoenix_view() {
                        v.update(cx, |v, cx| {
                            v.set_migrations_mix(
                                MixState::Running("mix ecto.migrations".into()),
                                cx,
                            )
                        });
                    }
                    self.phoenix_run_migration(MigrationCommand::Status, cx);
                    return;
                }
                let all = format!("{}\n{}", f.stdout, f.stderr);
                MixState::Failed(
                    migrations_failure(&all)
                        .map(str::to_owned)
                        .unwrap_or_else(|| last_line(&f))
                        .into(),
                )
            }
        };
        if let Some(v) = self.phoenix_view() {
            v.update(cx, |v, cx| v.set_migrations_mix(state, cx));
        }
        self.phoenix_models(cx);
    }

    // --- Demo driver ----------------------------------------------------------------------

    /// After the first facts: start the screenshot driver once (see [`driver`]).
    fn phoenix_driver_start(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = driver::mode() else { return };
        if std::mem::replace(&mut self.phoenix.driver_started, true) {
            return;
        }
        let handle = self.window;
        log::info!("perf: phoenix: driver {mode}");
        cx.spawn(async move |this, cx| {
            // Let the index publish first (the routes' targets come from it).
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| this.phoenix_drive(mode, window, cx))
                    .ok();
            })
            .ok();
            // Wait for the Mix job the mode started (at most a minute), then the paint.
            for _ in 0..300 {
                cx.background_executor().timer(TICK).await;
                let busy = this
                    .update(cx, |this, _| {
                        this.phoenix.routes_job.is_some() || this.phoenix.migration_job.is_some()
                    })
                    .unwrap_or(false);
                if !busy {
                    break;
                }
            }
            if mode == "confirm" {
                cx.update_window(handle, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.phoenix_confirm(MigrationCommand::RollbackOne, window, cx)
                    })
                    .ok();
                })
                .ok();
            }
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            cx.update_window(handle, |_, window, _| window.refresh())
                .ok();
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            log::info!("perf: phoenix: shot {mode}");
        })
        .detach();
    }

    fn phoenix_drive(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        match mode {
            "routes" => {
                self.phoenix_open(Tab::Routes, window, cx);
                if self.services.read(cx).mix_context().is_ok() {
                    self.phoenix_check_routes(cx);
                }
            }
            "schemas" => {
                self.phoenix_open(Tab::Schemas, window, cx);
                let want = driver::var("IRIDIS_PERF_PHOENIX_SCHEMA", "Shop.Store.Product");
                if let Some(v) = self.phoenix_view() {
                    cx.spawn(async move |_, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(400))
                            .await;
                        v.update(cx, |v, cx| v.select_schema(&want, cx));
                    })
                    .detach();
                }
            }
            "migrations" | "confirm" => self.phoenix_open(Tab::Migrations, window, cx),
            "problems" => {
                let file = root.join(driver::var(
                    "IRIDIS_PERF_PHOENIX_FILE",
                    "lib/shop_web/live/c23_product_show.ex",
                ));
                self.open_file(file, None, window, cx);
                self.show_problems(window, cx);
            }
            "heex" | "jump" => {
                let file = root.join(driver::var(
                    "IRIDIS_PERF_PHOENIX_FILE",
                    "lib/shop_web/live/c23_product_show.ex",
                ));
                let line: u32 = driver::var("IRIDIS_PERF_PHOENIX_LINE", "12")
                    .parse()
                    .unwrap_or(12);
                let col: u32 = driver::var("IRIDIS_PERF_PHOENIX_COL", "14")
                    .parse()
                    .unwrap_or(14);
                self.open_file(file.clone(), Some(line), window, cx);
                let jump = mode == "jump";
                cx.spawn_in(window, async move |this, cx| {
                    for _ in 0..50 {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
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
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    this.update_in(cx, |this, window, cx| {
                        this.editors
                            .update(cx, |e, cx| e.demo_cursor(line, col, window, cx));
                        let action: Box<dyn Action> = if jump {
                            Box::new(crate::actions::GoToDefinition)
                        } else {
                            Box::new(crate::actions::TriggerSuggest)
                        };
                        window.dispatch_action(action, cx);
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
    }
}

/// `IRIDIS_PERF_PHOENIX`: the Phoenix view's demo driver (C-23 screenshots). After the
/// first facts, by mode:
///
/// - `routes`: Routes, checked with `mix phx.routes` when the folder is trusted;
/// - `schemas`: Schemas with `IRIDIS_PERF_PHOENIX_SCHEMA` (default `Shop.Store.Product`)
///   selected;
/// - `migrations`: Migrations with their status;
/// - `confirm`: Migrations, then the Roll Back One confirmation;
/// - `heex`: `IRIDIS_PERF_PHOENIX_FILE` at `IRIDIS_PERF_PHOENIX_LINE`/`_COL` (0-based),
///   then completion there; `jump`: Go to Definition there instead;
/// - `problems`: that file with PROBLEMS open (its HEEx checks).
///
/// Each mode logs `perf: phoenix: shot <mode>` when the window shows it. The driver never
/// quits; its container does.
pub(crate) mod driver {
    use std::sync::OnceLock;

    /// The mode (read once).
    pub fn mode() -> Option<&'static str> {
        static M: OnceLock<Option<&'static str>> = OnceLock::new();
        *M.get_or_init(|| {
            let v = std::env::var("IRIDIS_PERF_PHOENIX").ok()?;
            [
                "routes",
                "schemas",
                "migrations",
                "confirm",
                "heex",
                "jump",
                "problems",
            ]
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::relevant;

    #[test]
    fn only_sources_templates_and_the_lock_rebuild() {
        let root = Path::new("/p");
        assert!(relevant(root, Path::new("/p/lib/a.ex")));
        assert!(relevant(root, Path::new("/p/lib/a/b.html.heex")));
        assert!(relevant(root, Path::new("/p/mix.lock")));
        assert!(relevant(root, Path::new("/p/config/dev.exs")));
        assert!(!relevant(root, Path::new("/p/_build/dev/lib/a.ex")));
        assert!(!relevant(root, Path::new("/p/assets/app.js")));
        assert!(!relevant(root, Path::new("/q/lib/a.ex")));
        assert!(!relevant(root, Path::new("/p/other.lock")));
    }
}
