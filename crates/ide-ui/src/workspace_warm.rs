//! Warm on open in the window (C-08 GUI: the checklist at the end of
//! `crates/ide-mix/README.md`; ADRs 0310–0311 for the core, 0400–0401 for this part).
//!
//! - **Setting.** Off by default ([`crate::settings::Warm`]); per user, with a per-folder
//!   override. The "Warm-Up on Open…" dialog edits it.
//! - **When.** Once per folder open, in the trusted flow only: after the toolchain is
//!   resolved and usable, and after the probe answered (or gave up within its own timeout:
//!   the services then emit the file-mode model). `ide_mix::warm::start` takes the
//!   `TrustedProject`; an untrusted folder has none, so nothing here can run there (G9).
//!   Trusting the folder later runs the trusted flow, which starts it then.
//! - **The handle** ([`WarmRun`]) lives here; opening another folder, revoking trust and
//!   closing the window drop it, which cancels the warm-up. Revoke calls the queue's
//!   `revoke` first (in `ProjectServices::revoke`), which ends a running warm job as
//!   `Revoked`.
//! - **Visible.** Each warm job is a muted row in the RUN dock (its Cancel stops the whole
//!   warm-up); `JobEvent::Yielded` marks the row ("Paused for your build", "continues at
//!   normal priority"). The status bar says queued / warming up / paused for your build /
//!   warmed up, and a failure stays there as a non-modal warning that opens the job's
//!   output. All of it is read from the warm-up's report on a 250 ms ticker that runs only
//!   while a warm-up does (a lock and a small clone per tick).
//! - **Perf driver** (`IRIDIS_PERF_WARM`, ADR 0403): marks `run.first_run_start` and
//!   `run.first_run_done` around the first user `mix run` after the warm-up.

use crate::design::TypeScale as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::*;
use ide_mix::jobs::{JobEvent, JobId, JobKind, JobRequest, JobState, Origin};
use ide_mix::project::ProjectModel;
use ide_mix::warm::{DepsMissing, SkipReason, Step, StepResult, WarmReport, WarmRun};

use super::Workspace;
use super::lsp_ui::Bottom;
use crate::exunit_ui::dock::mix_command;
use crate::perf::{self, Phase};
use crate::services::job_queue;
use crate::status::WarmTone;

/// How long "Warmed up" stays in the status bar.
const DONE_SHOWN: Duration = Duration::from_secs(20);
/// The ticker's period while a warm-up runs.
const TICK: Duration = Duration::from_millis(250);

/// The window's warm-on-open state.
#[derive(Default)]
pub(super) struct WarmUi {
    /// The user's setting, once read (off the UI thread, at each folder open).
    settings: Option<crate::settings::Warm>,
    /// The project model and whether a probe is still running.
    model: Option<Arc<ProjectModel>>,
    probing: bool,
    /// The start decision for this folder open was made (started, or not wanted).
    decided: bool,
    /// The running (or finished) warm-up of this folder open.
    run: Option<WarmRun>,
    started: Option<Instant>,
    /// Jobs already listed in the RUN dock.
    listed: Vec<JobId>,
    /// The last `Yielded` of the running job: requeued (true) or promoted.
    yielded: Option<(JobId, bool)>,
    /// The failed step's job (the status item opens it).
    failed_job: Option<JobId>,
    ticker: Option<Task<()>>,
    hide: Option<Task<()>>,
    /// The job-queue event forwarder (shared with the dependency fetch, C-13).
    events: Option<Task<()>>,
    /// The perf driver's first run (`IRIDIS_PERF_WARM`).
    driver_job: Option<JobId>,
    driver_started: bool,
    _quit: Option<Subscription>,
}

impl WarmUi {
    pub(super) fn new(cx: &mut Context<Workspace>) -> WarmUi {
        // Quitting stops a running warm-up at once (its job gets the queue's grace).
        let quit = cx.on_app_quit(|this: &mut Workspace, _| {
            if let Some(r) = &this.warm.run {
                r.cancel();
            }
            async {}
        });
        WarmUi {
            _quit: Some(quit),
            ..WarmUi::default()
        }
    }
}

impl Workspace {
    /// A folder is opening: drop the previous folder's warm-up (cancelling it) and read
    /// the setting for the new one.
    pub(super) fn warm_open(&mut self, cx: &mut Context<Self>) {
        self.warm_reset(cx);
        self.warm.settings = None;
        cx.spawn(async move |this, cx| {
            let s = cx
                .background_executor()
                .spawn(async move { crate::settings::Settings::load().warm })
                .await;
            this.update(cx, |this, cx| {
                this.warm.settings = Some(s);
                this.warm_maybe_start(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Trust changed (granted or revoked): the warm-up of the old state ends; a newly
    /// trusted folder decides again once its toolchain and probe are in.
    pub(super) fn warm_trust_changed(&mut self, cx: &mut Context<Self>) {
        self.warm_reset(cx);
    }

    fn warm_reset(&mut self, cx: &mut Context<Self>) {
        let w = &mut self.warm;
        w.run = None; // drop = cancel
        w.decided = false;
        w.model = None;
        w.probing = true;
        w.started = None;
        w.listed.clear();
        w.yielded = None;
        w.failed_job = None;
        w.ticker = None;
        w.hide = None;
        self.status.update(cx, |s, cx| s.set_warm(None, cx));
    }

    /// A new project model from the services (provisional, probed or file mode).
    pub(super) fn warm_model(
        &mut self,
        model: &Arc<ProjectModel>,
        probing: bool,
        cx: &mut Context<Self>,
    ) {
        self.warm.model = Some(model.clone());
        self.warm.probing = probing;
        self.warm_maybe_start(cx);
    }

    /// The services' runnable state changed (toolchain resolved, trust).
    pub(super) fn warm_runnable_changed(&mut self, cx: &mut Context<Self>) {
        self.warm_maybe_start(cx);
    }

    /// What this folder open's warm-up should do: the perf driver's setting, else the
    /// user's (per-folder override first).
    fn warm_settings(&self) -> Option<ide_mix::warm::WarmSettings> {
        if let Some(on) = perf::warm_driver() {
            return Some(ide_mix::warm::WarmSettings {
                enabled: on,
                ..ide_mix::warm::WarmSettings::default()
            });
        }
        let root = self.root.as_ref()?;
        Some(self.warm.settings.as_ref()?.effective(root))
    }

    /// Starts the warm-up when everything it needs is in (module docs); at most once per
    /// folder open.
    fn warm_maybe_start(&mut self, cx: &mut Context<Self>) {
        if self.warm.decided || self.warm.probing {
            return;
        }
        let Some(model) = self.warm.model.clone() else {
            return;
        };
        let Ok((token, toolchain)) = self.services.read(cx).mix_context() else {
            return;
        };
        let Some(settings) = self.warm_settings() else {
            return;
        };
        self.warm.decided = true;
        if !settings.enabled {
            log::info!("warm-up: off for this folder");
            self.warm_driver_ready(cx);
            return;
        }
        self.warm_ensure_events(cx);
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            // `start` checks the dependencies (file reads, < 1 ms) and spawns its thread.
            let run = cx
                .background_executor()
                .spawn(async move {
                    // A folder that is not a Mix project has nothing to warm.
                    if !model.root.join("mix.exs").is_file() {
                        return None;
                    }
                    ide_mix::warm::start(&job_queue(), &token, &toolchain, &model, &settings)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.root != root || !this.warm.decided {
                    return; // the folder or its trust changed meanwhile: drop it (cancels)
                }
                match run {
                    Some(run) => {
                        log::info!("warm-up: started ({} step(s))", run.report().steps.len());
                        this.warm.run = Some(run);
                        this.warm.started = Some(Instant::now());
                        this.warm_tick(cx);
                        this.warm_ensure_ticker(cx);
                    }
                    None => {
                        log::info!("warm-up: nothing to do");
                        this.warm_driver_ready(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// A transient status-bar message.
    pub(super) fn status_notice(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        let msg = msg.into();
        self.status.update(cx, |s, cx| s.notice(msg, cx));
    }

    /// Cancel Warm-Up (palette, the RUN dock's Cancel on a warm row).
    pub(super) fn warm_cancel(&mut self, cx: &mut Context<Self>) {
        match &self.warm.run {
            Some(r) if !r.report().finished => {
                r.cancel();
                self.status_notice("Warm-up cancelled: later steps will not start", cx);
            }
            _ => self.status_notice("No warm-up is running", cx),
        }
    }

    /// The status item was clicked: the RUN dock, at the failed job or the current one.
    pub(super) fn warm_status_clicked(&mut self, cx: &mut Context<Self>) {
        let id = self
            .warm
            .failed_job
            .or_else(|| self.warm.run.as_ref().and_then(WarmRun::current_job))
            .or_else(|| self.warm.listed.last().copied());
        if let Some(id) = id {
            self.tests_ui.dock.update(cx, |d, cx| d.select(id, cx));
        }
        self.lsp_ui.bottom = Some(Bottom::Run);
        cx.notify();
    }

    fn warm_ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.warm.ticker.is_some() {
            return;
        }
        self.warm.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let go = this
                    .update(cx, |this, cx| this.warm_tick(cx))
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
            this.update(cx, |this, _| this.warm.ticker = None).ok();
        }));
    }

    /// Reads the warm-up's report: new jobs go to the RUN dock, the status item follows.
    /// Returns whether it is still running.
    fn warm_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(run) = &self.warm.run else {
            return false;
        };
        let report = run.report();
        let jobs = run.jobs();
        let current = run.current_job();
        let cwd = self.root.clone().unwrap_or_default();
        let views = job_queue().jobs();
        for h in jobs {
            let id = h.id();
            if self.warm.listed.contains(&id) {
                continue;
            }
            self.warm.listed.push(id);
            let step = report.steps.iter().find_map(|(s, r)| match r {
                StepResult::Running(j) if *j == id => Some(s),
                StepResult::Ran(rec) if rec.id == id => Some(s),
                _ => None,
            });
            let title: SharedString = step.map_or_else(|| "Warm-up".to_owned(), step_title).into();
            let command: SharedString = views
                .iter()
                .find(|v| v.id == id)
                .map(|v| {
                    v.argv
                        .iter()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_else(|| match step {
                    Some(Step::DepsGet(_)) => mix_command(&JobKind::DepsGet, &[]),
                    _ => mix_command(&JobKind::Compile, &[]),
                })
                .into();
            let cwd = cwd.clone();
            self.tests_ui
                .dock
                .update(cx, |d, cx| d.add_warm(h, title, command, cwd, cx));
        }
        let state =
            current.and_then(|id| views.iter().find(|v| v.id == id).map(|v| v.state.clone()));
        let yielded = self
            .warm
            .yielded
            .filter(|(id, _)| Some(*id) == current)
            .map(|(_, r)| r);
        let elapsed = self.warm.started.map(|s| s.elapsed()).unwrap_or_default();
        let shown = status_text(&report, state.as_ref(), yielded, elapsed);
        if report.finished && self.warm.hide.is_none() {
            self.warm_finished(&report, cx);
        }
        self.status.update(cx, |s, cx| {
            s.set_warm(shown.map(|(t, tone)| (t.into(), tone)), cx)
        });
        !report.finished
    }

    /// The warm-up ended: log it, keep a failure visible, hide success after a while.
    fn warm_finished(&mut self, report: &WarmReport, cx: &mut Context<Self>) {
        let failed = report.steps.iter().find_map(|(_, r)| match r {
            StepResult::Ran(rec) if !rec.outcome.success() => Some(rec.id),
            _ => None,
        });
        log::info!(
            "warm-up finished: {} in {:.1} s",
            if report.cancelled {
                "cancelled"
            } else if report.success() {
                "ok"
            } else {
                "failed"
            },
            self.warm.started.map_or(0.0, |s| s.elapsed().as_secs_f64())
        );
        self.warm.failed_job = failed;
        if failed.is_none()
            && !report
                .steps
                .iter()
                .any(|(_, r)| matches!(r, StepResult::Refused(_)))
        {
            self.warm.hide = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DONE_SHOWN).await;
                this.update(cx, |this, cx| {
                    this.status.update(cx, |s, cx| s.set_warm(None, cx))
                })
                .ok();
            }));
        } else {
            // Keep the item (a warning); `hide` marks the end as handled.
            self.warm.hide = Some(Task::ready(()));
        }
        if report.success() {
            self.warm_driver_ready(cx);
        } else if perf::warm_driver().is_some() {
            log::error!("perf: the warm-up did not succeed; quitting without the first run");
            cx.quit();
        }
    }

    /// Forwards the job queue's events to the UI thread (once per window): warm jobs'
    /// `Yielded`, the perf driver's first run, the dependency fetch's progress (C-13).
    pub(super) fn warm_ensure_events(&mut self, cx: &mut Context<Self>) {
        if self.warm.events.is_some() {
            return;
        }
        let rx = job_queue().subscribe();
        let (tx, arx) = async_channel::unbounded::<JobEvent>();
        let spawned = std::thread::Builder::new()
            .name("iridis-ui-jobs".into())
            .spawn(move || {
                while let Ok(ev) = rx.recv() {
                    if tx.send_blocking(ev).is_err() {
                        break;
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("job events: could not start the forwarder: {e}");
            return;
        }
        self.warm.events = Some(cx.spawn(async move |this, cx| {
            while let Ok(ev) = arx.recv().await {
                if this.update(cx, |this, cx| this.job_event(ev, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn job_event(&mut self, ev: JobEvent, cx: &mut Context<Self>) {
        match &ev {
            JobEvent::Yielded { id, requeued, .. } if self.warm.listed.contains(id) => {
                let (id, requeued) = (*id, *requeued);
                log::info!(
                    "warm-up: {id} made way for a user job ({})",
                    if requeued { "requeued" } else { "promoted" }
                );
                self.warm.yielded = Some((id, requeued));
                self.tests_ui
                    .dock
                    .update(cx, |d, cx| d.note_yield(id, requeued, cx));
                self.warm_tick(cx);
            }
            JobEvent::Finished(rec) if Some(rec.id) == self.warm.driver_job => {
                log::info!(
                    "perf: first run finished ({:?}) in {:.0} ms after the click",
                    rec.outcome,
                    rec.stopped
                        .duration_since(rec.queued_at)
                        .unwrap_or_default()
                        .as_secs_f64()
                        * 1000.0
                );
                self.warm.driver_job = None;
                perf::reached(Phase::RunFirstRunDone, cx);
            }
            _ => {}
        }
        self.fetch_job_event(&ev, cx);
    }

    /// Perf driver (`IRIDIS_PERF_WARM`): the warm-up is done (or off): the "user" starts
    /// the first run now, exactly as Mix: Run Task… would (`Origin::User`, RUN dock row).
    fn warm_driver_ready(&mut self, cx: &mut Context<Self>) {
        if perf::warm_driver().is_none() || self.warm.driver_started {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let Ok((token, toolchain)) = self.services.read(cx).mix_context() else {
            return;
        };
        self.warm.driver_started = true;
        self.warm_ensure_events(cx);
        let args = vec!["-e".to_owned(), "IO.puts(:iridis_first_run)".to_owned()];
        let kind = JobKind::Task("run".into());
        let mut req = JobRequest::new(kind.clone(), root.clone())
            .args(args.iter())
            .origin(Origin::User);
        if let Some(p) = self
            .warm
            .model
            .as_ref()
            .and_then(|m| m.probe.as_ref())
            .filter(|p| p.mix_env == "dev")
        {
            req = req.build_path(&p.build_path);
        }
        perf::mark(Phase::RunFirstRunStart);
        match job_queue().submit(&token, &toolchain, req) {
            Ok(h) => {
                log::info!("perf: first run submitted as {}", h.id());
                self.warm.driver_job = Some(h.id());
                let command: SharedString = mix_command(&kind, &args).into();
                self.tests_ui.dock.update(cx, |d, cx| {
                    d.add_mix(h, "mix run (first run)".into(), command, root, cx)
                });
            }
            Err(e) => {
                log::error!("perf: the first run was refused: {e}");
                cx.quit();
            }
        }
    }

    /// "Warm-Up on Open…": the setting, the folder's override, and what it does.
    pub(super) fn warm_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let folder = self.root.clone();
        if self.warm.settings.is_none() {
            self.warm.settings = Some(crate::settings::Settings::load().warm);
        }
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let Some(ws) = weak.upgrade() else {
                return dialog;
            };
            let w = ws.read(cx);
            let s = w.warm.settings.clone().unwrap_or_default();
            let trusted = w.trust_ui.trusted;
            let muted = cx.theme().muted_foreground;
            let set = |weak: WeakEntity<Workspace>, f: fn(&mut crate::settings::Warm, bool)| {
                move |v: &bool, window: &mut Window, cx: &mut App| {
                    let v = *v;
                    weak.update(cx, |this, cx| this.warm_change(move |s| f(s, v), cx))
                        .ok();
                    window.refresh();
                }
            };
            let mut body = div()
                .flex()
                .flex_col()
                .gap_2()
                .text_ui()
                .child(
                    Checkbox::new("warm-on")
                        .label("Warm up on open (fetch dependencies and compile in the background)")
                        .checked(s.on_open)
                        .on_click(set(weak.clone(), |s, v| s.on_open = v)),
                )
                .child(div().pl_6().text_small().text_color(muted).child(
                    "Runs `mix deps.get` (only when dependencies are missing) and `mix compile` \
                     at low priority when a trusted project opens. Your own builds always go \
                     first.",
                ))
                .child(
                    div().pl_6().child(
                        Checkbox::new("warm-test")
                            .label("Also compile the test environment")
                            .checked(s.test_env)
                            .on_click(set(weak.clone(), |s, v| s.test_env = v)),
                    ),
                )
                .child(
                    div().pl_6().child(
                        Checkbox::new("warm-deps")
                            .label("Fetch missing dependencies")
                            .checked(s.fetch_deps)
                            .on_click(set(weak.clone(), |s, v| s.fetch_deps = v)),
                    ),
                );
            if let Some(folder) = folder.clone() {
                let current = s.folder(&folder);
                let name = folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| folder.display().to_string());
                let choice = |id: &'static str, label: &'static str, value: Option<bool>| {
                    let (weak, folder) = (weak.clone(), folder.clone());
                    let b = Button::new(id).label(label).small();
                    let b = if current == value { b.primary() } else { b.outline() };
                    b.on_click(move |_, window, cx| {
                        let folder = folder.clone();
                        weak.update(cx, |this, cx| {
                            this.warm_change(move |s| s.set_folder(&folder, value), cx)
                        })
                        .ok();
                        window.refresh();
                    })
                };
                body = body
                    .child(div().pt_2().child(format!("For {name}:")))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(choice("warm-folder-default", "Use the setting above", None))
                            .child(choice("warm-folder-on", "Always warm up", Some(true)))
                            .child(choice("warm-folder-off", "Never warm up", Some(false))),
                    );
            }
            body = body.child(div().pt_2().text_small().text_color(muted).child(if trusted {
                "Only trusted folders are warmed up. Progress shows in the status bar and the RUN dock."
            } else {
                "This folder is not trusted: nothing in it runs, so it is never warmed up."
            }));
            dialog.title("Warm-Up on Open").w(px(560.)).child(body)
        });
    }

    /// Applies a settings change: saved off the UI thread; turning it on for an open,
    /// trusted folder that was not warmed starts it now, turning it off stops it.
    fn warm_change(
        &mut self,
        f: impl Fn(&mut crate::settings::Warm) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let mut s = self.warm.settings.clone().unwrap_or_default();
        f(&mut s);
        self.warm.settings = Some(s);
        cx.background_executor()
            .spawn(async move { crate::settings::Settings::update(|all| f(&mut all.warm)) })
            .detach();
        let Some(want) = self.warm_settings() else {
            return;
        };
        let running = self.warm.run.as_ref().is_some_and(|r| !r.report().finished);
        if !want.enabled && running {
            self.warm_cancel(cx);
        } else if want.enabled && self.warm.decided && self.warm.run.is_none() {
            self.warm.decided = false;
            self.warm_maybe_start(cx);
        }
        cx.notify();
    }
}

/// The RUN dock title of a warm step.
fn step_title(step: &Step) -> String {
    match step {
        Step::DepsGet(why) => format!("Warm-up: fetch dependencies ({})", deps_reason(why)),
        Step::Compile { env } => format!("Warm-up: compile ({env})"),
    }
}

/// Why `deps.get` runs, in a few words.
pub(super) fn deps_reason(why: &DepsMissing) -> String {
    match why {
        DepsMissing::NoLock => "no mix.lock".to_owned(),
        DepsMissing::NotLocked(a) => format!("{a} not locked"),
        DepsMissing::NotFetched(a) => format!("{a} not fetched"),
        DepsMissing::Outdated {
            app,
            locked,
            fetched: Some(f),
        } => format!("{app} {f}, locked {locked}"),
        DepsMissing::Outdated { app, locked, .. } => format!("{app} not at {locked}"),
    }
}

fn step_doing(step: &Step) -> String {
    match step {
        Step::DepsGet(_) => "fetching dependencies".to_owned(),
        Step::Compile { env } => format!("compiling ({env})"),
    }
}

/// The status item for a warm-up's `report`: the running job's queue `state`, whether it
/// last made way for a user job (`yielded`: requeued or promoted), and the time since it
/// started. `None`: nothing to show.
pub(super) fn status_text(
    report: &WarmReport,
    state: Option<&JobState>,
    yielded: Option<bool>,
    elapsed: Duration,
) -> Option<(String, WarmTone)> {
    if !report.finished {
        let running = report
            .steps
            .iter()
            .find(|(_, r)| matches!(r, StepResult::Running(_)))
            .map(|(s, _)| s);
        let Some(step) = running else {
            return Some(("Warm-up starting…".to_owned(), WarmTone::Busy));
        };
        let doing = step_doing(step);
        let text = match (state, yielded) {
            (Some(JobState::Queued { .. }), Some(true)) => {
                format!("Warm-up paused for your build ({doing} next)")
            }
            (Some(JobState::Queued { .. }), _) => format!("Warm-up queued ({doing})"),
            (Some(JobState::WaitingForMix { .. }), _) => {
                format!("Warm-up waiting for Mix ({doing})")
            }
            (_, Some(false)) => format!("Warming up: {doing} at normal priority for your build"),
            _ => format!("Warming up: {doing}…"),
        };
        return Some((text, WarmTone::Busy));
    }
    if report.cancelled {
        return Some(("Warm-up cancelled".to_owned(), WarmTone::Done));
    }
    for (step, r) in &report.steps {
        match r {
            StepResult::Ran(rec) if !rec.outcome.success() => {
                let cmd = match step {
                    Step::DepsGet(_) => "mix deps.get",
                    Step::Compile { .. } => "mix compile",
                };
                let how = match &rec.outcome {
                    ide_mix::jobs::Outcome::Completed {
                        exit: Some(ide_proc::ExitInfo::Code(c)),
                    } => format!("exited {c}"),
                    ide_mix::jobs::Outcome::Revoked { .. } => "stopped (trust revoked)".to_owned(),
                    ide_mix::jobs::Outcome::FailedToSpawn { message, .. } => {
                        format!("could not start ({message})")
                    }
                    _ => "failed".to_owned(),
                };
                return Some((
                    format!("Warm-up failed: `{cmd}` {how} — show output"),
                    WarmTone::Warning,
                ));
            }
            StepResult::Refused(why) => {
                return Some((format!("Warm-up not started: {why}"), WarmTone::Warning));
            }
            _ => {}
        }
    }
    let compiled: Vec<&str> = report
        .steps
        .iter()
        .filter_map(|(s, r)| match (s, r) {
            (Step::Compile { env }, StepResult::Ran(_)) => Some(env.as_str()),
            _ => None,
        })
        .collect();
    if compiled.is_empty() {
        let why = report.steps.iter().find_map(|(_, r)| match r {
            StepResult::Skipped(SkipReason::UserCompiled(_) | SkipReason::UserCompiling(_)) => {
                Some("your own build did it")
            }
            _ => None,
        });
        return Some((
            format!(
                "Warm-up: nothing to do{}",
                why.map(|w| format!(" ({w})")).unwrap_or_default()
            ),
            WarmTone::Done,
        ));
    }
    Some((
        format!(
            "Warmed up ({}) in {:.1} s",
            compiled.join(", "),
            elapsed.as_secs_f64()
        ),
        WarmTone::Done,
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        DepsMissing, Duration, JobId, JobState, SkipReason, Step, StepResult, WarmReport, WarmTone,
        deps_reason, status_text, step_title,
    };
    use std::time::SystemTime;

    fn report(steps: Vec<(Step, StepResult)>, finished: bool, cancelled: bool) -> WarmReport {
        WarmReport {
            started: SystemTime::now(),
            steps,
            finished,
            cancelled,
        }
    }

    fn compile(env: &str) -> Step {
        Step::Compile { env: env.into() }
    }

    #[test]
    fn running_states_say_queued_compiling_paused_promoted() {
        let r = report(
            vec![(compile("dev"), StepResult::Running(JobId(3)))],
            false,
            false,
        );
        let queued = JobState::Queued {
            position: 1,
            behind: JobId(4),
        };
        let running = JobState::Running {
            run_id: None,
            pid: None,
        };
        let s = |st: Option<&JobState>, y| status_text(&r, st, y, Duration::ZERO).unwrap();
        assert_eq!(s(Some(&queued), None).0, "Warm-up queued (compiling (dev))");
        assert_eq!(s(Some(&running), None).0, "Warming up: compiling (dev)…");
        assert_eq!(
            s(Some(&queued), Some(true)).0,
            "Warm-up paused for your build (compiling (dev) next)"
        );
        assert!(
            s(Some(&running), Some(false))
                .0
                .contains("normal priority for your build")
        );
        assert_eq!(s(Some(&running), None).1, WarmTone::Busy);
        let pending = report(vec![(compile("dev"), StepResult::Pending)], false, false);
        assert_eq!(
            status_text(&pending, None, None, Duration::ZERO).unwrap().0,
            "Warm-up starting…"
        );
    }

    #[test]
    fn finished_states() {
        let skipped = report(
            vec![
                (
                    Step::DepsGet(DepsMissing::NoLock),
                    StepResult::Skipped(SkipReason::DepsUpToDate),
                ),
                (
                    compile("dev"),
                    StepResult::Skipped(SkipReason::UserCompiled(JobId(1))),
                ),
            ],
            true,
            false,
        );
        let (t, tone) = status_text(&skipped, None, None, Duration::ZERO).unwrap();
        assert_eq!(t, "Warm-up: nothing to do (your own build did it)");
        assert_eq!(tone, WarmTone::Done);
        let cancelled = report(vec![(compile("dev"), StepResult::Pending)], true, true);
        assert_eq!(
            status_text(&cancelled, None, None, Duration::ZERO)
                .unwrap()
                .0,
            "Warm-up cancelled"
        );
        let refused = report(
            vec![(compile("dev"), StepResult::Refused("no mix".into()))],
            true,
            false,
        );
        let (t, tone) = status_text(&refused, None, None, Duration::ZERO).unwrap();
        assert!(t.starts_with("Warm-up not started"));
        assert_eq!(tone, WarmTone::Warning);
    }

    #[test]
    fn deps_reasons_are_short() {
        assert_eq!(
            deps_reason(&DepsMissing::NotFetched("phoenix".into())),
            "phoenix not fetched"
        );
        assert_eq!(
            deps_reason(&DepsMissing::Outdated {
                app: "plug".into(),
                locked: "1.16.0".into(),
                fetched: Some("1.15.0".into())
            }),
            "plug 1.15.0, locked 1.16.0"
        );
        assert_eq!(
            step_title(&Step::DepsGet(DepsMissing::NoLock)),
            "Warm-up: fetch dependencies (no mix.lock)"
        );
        assert_eq!(step_title(&compile("test")), "Warm-up: compile (test)");
    }
}
