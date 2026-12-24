//! The TERMINAL tab of the bottom panel (ticket C-06; ADRs 0411, 0414, 0415): shells and
//! run-configuration runs, one [`TerminalView`] per tab.
//!
//! - **Shells** start the user's shell ([`ide_term::shell::user_shell`]) in the project
//!   root. In a trusted folder they get the resolved toolchain's environment (its bin
//!   directories first on `PATH`) and are recorded under the folder's trust token, so
//!   revoking trust stops them. In an untrusted folder a shell starts only when the user
//!   asks (the tab never opens one by itself, nothing is restored), without the toolchain
//!   environment, and the tab says so (ADR 0415).
//! - **Run configurations** need trust: the command is built by
//!   [`ide_mix::run_config::command_spec`], takes the build root through the job queue
//!   (queued behind other compiles; held until exit for Mix tasks, until boot for IEx and
//!   servers), and runs in its own tab with Stop and Restart.
//! - **Processes** are owned (ide-proc): closing a tab, changing folders or quitting stops
//!   its tree off the UI thread; nothing outlives the window.

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::jobs::{JobRequest, Reservation};
use ide_mix::reload::{Reloader, Status};
use ide_mix::run_config::{self, BootWatch, RunConfig, SessionSecrets};
use ide_mix::{Toolchain, TrustedProject};
use ide_proc::{ExitInfo, PtyProcess, PtySize, StopOptions};
use ide_term::emu::{DEFAULT_SCROLLBACK, Emu, Size as TermSize};
use ide_term::links::{Roots, Target};
use ide_term::session::{Session, Tap};
use ide_term::shell;

use super::{TerminalEvent, TerminalView, wake_pair};
use crate::iterate::{OutputTap, SessionKey, Sink};
use crate::runtime_ui::view::button;
use crate::services::{job_queue, supervisor};

/// How long a run configuration waits for the build root.
const QUEUE_WAIT: Duration = Duration::from_secs(600);

/// Where terminals run: the open folder, its trust and toolchain.
#[derive(Clone)]
pub struct PanelContext {
    pub root: PathBuf,
    pub token: Option<TrustedProject>,
    pub toolchain: Option<Arc<Toolchain>>,
    pub roots: Arc<Roots>,
}

impl PanelContext {
    fn trusted(&self) -> Option<(&TrustedProject, &Arc<Toolchain>)> {
        match (&self.token, &self.toolchain) {
            (Some(t), Some(tc)) if t.is_valid() && tc.is_usable() => Some((t, tc)),
            _ => None,
        }
    }
}

/// What the panel asks the workspace for.
pub enum PanelEvent {
    Open(Target),
    Notice(SharedString),
    /// Show the Run Configurations dialog.
    ShowConfigs,
    /// Run this configuration again (Restart).
    Restart(String),
    /// A tab was added and made active (the workspace focuses it).
    TabAdded,
    /// A run configuration's process started in tab `tab` (C-10: its reload state is
    /// tracked from now on).
    RunStarted {
        tab: u64,
        reloader: Reloader,
        mix_env: Option<String>,
    },
    /// Tab `tab`'s run ended or the tab closed.
    RunEnded(u64),
    /// The Recompile button of IEx tab `tab`.
    Recompile(u64),
}

#[derive(Clone, PartialEq, Eq)]
enum TabKind {
    Shell,
    Config(String),
    /// A git command line (fetch, pull, push: C-09b, ADR 0817).
    Git,
}

pub type PtySlot = Arc<Mutex<Option<PtyProcess>>>;
type ResSlot = Arc<Mutex<Option<Reservation>>>;

struct Tab {
    id: u64,
    kind: TabKind,
    title: SharedString,
    program_title: Option<SharedString>,
    view: Entity<TerminalView>,
    pty: PtySlot,
    reservation: ResSlot,
    exited: Option<SharedString>,
    started: Instant,
    untrusted: bool,
    /// How a run configuration's session loads saved code (C-10).
    reloader: Option<Reloader>,
    /// Its reload state, as the workspace last set it.
    reload: Option<Status>,
    _sub: Subscription,
}

/// A starting run configuration (waiting for the build root).
struct Pending {
    name: String,
    since: Instant,
}

/// See the module docs.
pub struct TerminalPanel {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    ctx: Option<PanelContext>,
    size: PtySize,
    pending: Vec<Pending>,
    /// Secret values entered this session (never written; ADR 0414).
    pub secrets: SessionSecrets,
    /// Where run configurations' output taps send reload-relevant lines (C-10).
    pub reload_tx: Option<Sink>,
    /// The setting `debug.enable_on_launch` (DBG-09; set by the workspace): a run
    /// configuration that boots the app starts its VM with `+D` on OTP 29+.
    pub debug_on_launch: bool,
    focus: FocusHandle,
}

/// Whether a run configuration boots the app (`mix phx.server`, `mix run --no-halt`,
/// `iex -S mix …`): those VMs get `+D` (DBG-09; ADR 0910). Short tasks, tests and custom
/// programs do not.
pub fn boots_app(cfg: &RunConfig) -> bool {
    match &cfg.command {
        run_config::Command::Mix { task, args } => {
            task == "phx.server" || (task == "run" && args.iter().any(|a| a == "--no-halt"))
        }
        run_config::Command::Iex { args } => args.first().is_none_or(|t| t != "test"),
        run_config::Command::Custom { .. } => false,
    }
}

impl EventEmitter<PanelEvent> for TerminalPanel {}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn exit_text(e: Option<ExitInfo>) -> String {
    match e {
        Some(ExitInfo::Code(c)) => format!("exited with code {c}"),
        Some(ExitInfo::Signal(s)) => format!("ended by signal {s}"),
        None => "ended".to_owned(),
    }
}

impl TerminalPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Quitting: stop every tab's tree in parallel (1 s grace), within the quit. The
        // crash reaper covers a quit that does not get here.
        cx.on_app_quit(|this: &mut Self, _| {
            let stops: Vec<_> = this
                .tabs
                .drain(..)
                .filter_map(|t| lock(&t.pty).take())
                .map(|mut p| {
                    std::thread::spawn(move || {
                        let _ = p.stop(StopOptions::with_grace(Duration::from_secs(1)));
                    })
                })
                .collect();
            for s in stops {
                let _ = s.join();
            }
            async {}
        })
        .detach();
        TerminalPanel {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            ctx: None,
            size: PtySize {
                rows: 24,
                cols: 100,
            },
            pending: Vec::new(),
            secrets: SessionSecrets::default(),
            debug_on_launch: crate::settings::Debug::default().enable_on_launch,
            reload_tx: None,
            focus: cx.focus_handle(),
        }
    }

    /// The folder changed, or its trust or toolchain did.
    pub fn set_context(&mut self, ctx: Option<PanelContext>, cx: &mut Context<Self>) {
        let roots = ctx.as_ref().map(|c| c.roots.clone());
        self.ctx = ctx;
        if let Some(r) = roots {
            for t in &self.tabs {
                t.view.update(cx, |v, _| v.set_roots(r.clone()));
            }
        }
        cx.notify();
    }

    /// True while a tab's process runs.
    pub fn active_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.exited.is_none()).count()
    }

    /// The tabs whose process still runs, for Refresh Project's question (ADR 1230): each
    /// one's process and whether it is a shell (a shell counts as busy only while it runs a
    /// command; a run configuration or git command always does). Starting runs count as
    /// busy, with no process yet.
    pub fn live_sessions(&self) -> Vec<(bool, Option<PtySlot>)> {
        self.tabs
            .iter()
            .filter(|t| t.exited.is_none())
            .map(|t| (t.kind == TabKind::Shell, Some(t.pty.clone())))
            .chain(self.pending.iter().map(|_| (false, None)))
            .collect()
    }

    /// True if there is no tab.
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty() && self.pending.is_empty()
    }

    /// The trusted folder's terminals start a shell when the panel is first shown; an
    /// untrusted folder's wait for the user (ADR 0415).
    pub fn ensure_shell(&mut self, cx: &mut Context<Self>) {
        if self.is_empty() && self.ctx.as_ref().is_some_and(|c| c.trusted().is_some()) {
            self.new_shell(cx);
        }
    }

    /// The active tab's view focus, if any.
    pub fn focus_target(&self, cx: &App) -> FocusHandle {
        self.tabs
            .get(self.active)
            .map(|t| t.view.read(cx).focus_handle().clone())
            .unwrap_or_else(|| self.focus.clone())
    }

    /// The terminal session of tab `id` (C-10: Recompile types into it).
    pub fn session_of(&self, id: u64, cx: &App) -> Option<Arc<Session>> {
        self.tabs
            .iter()
            .find(|t| t.id == id && t.exited.is_none())
            .map(|t| t.view.read(cx).session().clone())
    }

    /// The active tab, if it runs a configuration whose session recompiles (IEx).
    pub fn active_iex_tab(&self) -> Option<u64> {
        self.tabs
            .get(self.active)
            .filter(|t| t.exited.is_none() && t.reloader.is_some_and(Reloader::recompiles))
            .map(|t| t.id)
    }

    /// Whether tab `id`'s process tree includes OS process `pid` (C-10: the VM that sent a
    /// Mix compile notification).
    pub fn owns_pid(&self, id: u64, pid: u32) -> bool {
        let Some(t) = self.tabs.iter().find(|t| t.id == id) else {
            return false;
        };
        let g = lock(&t.pty);
        let Some(p) = g.as_ref() else { return false };
        p.process().pid() == pid
            || p.process()
                .live_processes()
                .is_ok_and(|ps| ps.iter().any(|x| x.pid == pid))
    }

    /// Tab `id`'s reload state (drawn after its title).
    pub fn set_reload(&mut self, id: u64, status: Option<Status>, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
            && t.reload != status
        {
            t.reload = status;
            cx.notify();
        }
    }

    /// The active tab's view (perf driver, tests).
    pub fn active_view(&self) -> Option<Entity<TerminalView>> {
        self.tabs.get(self.active).map(|t| t.view.clone())
    }

    /// The tabs for the journey probe (ADR 1170): id, kind, whether its process ended,
    /// and which is active.
    pub fn journey_json(&self, focused: bool) -> serde_json::Value {
        let tabs: Vec<serde_json::Value> = self
            .tabs
            .iter()
            .map(|t| {
                serde_json::json!({
                    "id": t.id,
                    "kind": match &t.kind {
                        TabKind::Shell => "shell",
                        TabKind::Config(_) => "config",
                        TabKind::Git => "git",
                    },
                    "exited": t.exited.is_some(),
                })
            })
            .collect();
        serde_json::json!({
            "tabs": tabs,
            "active": self.tabs.get(self.active).map(|t| t.id),
            "pending": self.pending.len(),
            "focused": focused,
        })
    }

    /// Closes tab `id` as its × does (the soak's driver command; ADR 1170). False when there
    /// is no such tab.
    #[cfg(feature = "driver")]
    pub fn close_id(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        match self.tabs.iter().position(|t| t.id == id) {
            Some(i) => {
                self.close(i, cx);
                true
            }
            None => false,
        }
    }

    /// Starts a shell in the project root (see the module docs).
    pub fn new_shell(&mut self, cx: &mut Context<Self>) {
        let Some(ctx) = self.ctx.clone() else {
            cx.emit(PanelEvent::Notice(
                "Open a folder to start a terminal".into(),
            ));
            return;
        };
        let sh = shell::user_shell();
        let mut spec = shell::shell_command(&sh, &ctx.root, env!("CARGO_PKG_VERSION"));
        // Trusted: recorded under the token (revoking stops it), with the toolchain's
        // environment when it is usable. Untrusted: the user's own shell, nothing added.
        let token = ctx.token.clone().filter(TrustedProject::is_valid);
        let toolchain = ctx.toolchain.clone().filter(|tc| tc.is_usable());
        let banner: Option<&'static [u8]> = match (&token, &toolchain) {
            (Some(_), Some(tc)) => {
                spec = tc.apply_env(spec);
                None
            }
            (Some(_), None) => Some(
                b"\x1b[2m[no usable Elixir toolchain yet: this shell has your own PATH]\x1b[0m\r\n",
            ),
            (None, _) => Some(
                b"\x1b[2m[untrusted folder: this is your shell; Iridis added no toolchain PATH]\x1b[0m\r\n",
            ),
        };
        let size = self.size;
        let n = self
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Shell)
            .count();
        let title: SharedString = if n == 0 {
            sh.name.clone().into()
        } else {
            format!("{} {}", sh.name, n + 1).into()
        };
        let untrusted = token.is_none();
        let task = cx.background_spawn(async move {
            match &token {
                Some(token) => token.spawn_pty(&supervisor(), &spec, size),
                None => supervisor().spawn_pty(&spec, size),
            }
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| match r {
                Ok(pty) => {
                    log::info!(
                        "terminal: started {} (untrusted: {untrusted})",
                        sh.program.display()
                    );
                    this.add_tab(TabKind::Shell, title, pty, None, untrusted, None, cx);
                    if let (Some(b), Some(tab)) = (banner, this.tabs.last()) {
                        tab.view.update(cx, |v, cx| v.print(b, cx));
                    }
                }
                Err(e) => cx.emit(PanelEvent::Notice(
                    format!("Could not start {}: {e}", sh.program.display()).into(),
                )),
            })
            .ok();
        })
        .detach();
    }

    /// Runs a git command line in a new tab (fetch, pull, push: C-09b, ADR 0817): git's
    /// output as it prints it, and its own credential helpers and prompts in the terminal.
    /// The tab stays after git exits so the output can be read.
    pub fn run_git(
        &mut self,
        spec: ide_proc::CommandSpec,
        title: SharedString,
        untrusted: bool,
        cx: &mut Context<Self>,
    ) {
        let spec = shell::terminal_env(spec, env!("CARGO_PKG_VERSION"));
        let size = self.size;
        let task = cx.background_spawn(async move { supervisor().spawn_pty(&spec, size) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| match r {
                Ok(pty) => this.add_tab(TabKind::Git, title, pty, None, untrusted, None, cx),
                Err(e) => cx.emit(PanelEvent::Notice(
                    format!("Could not start git: {e}").into(),
                )),
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn add_tab(
        &mut self,
        kind: TabKind,
        title: SharedString,
        mut pty: PtyProcess,
        tap: Option<(Tap, ResSlot)>,
        untrusted: bool,
        reloader: Option<Reloader>,
        cx: &mut Context<Self>,
    ) {
        let size = TermSize::new(self.size.rows, self.size.cols);
        let (wake, rx) = wake_pair();
        let writer = pty
            .writer()
            .ok()
            .map(|w| Box::new(w) as Box<dyn std::io::Write + Send>);
        let Some(reader) = pty.take_reader() else {
            return;
        };
        let (tap, reservation) = match tap {
            Some((t, r)) => (Some(t), r),
            None => (None, Arc::new(Mutex::new(None))),
        };
        let session = Arc::new(Session::start(
            reader,
            writer,
            Emu::new(size, DEFAULT_SCROLLBACK),
            wake,
            tap,
        ));
        let slot: PtySlot = Arc::new(Mutex::new(Some(pty)));
        let (s2, p2) = (session.clone(), slot.clone());
        let on_resize: super::element::OnResize = std::rc::Rc::new(move |size, _cx| {
            super::resize_screen(&s2, size);
            if let Some(p) = lock(&p2).as_ref() {
                let _ = p.resize(PtySize {
                    rows: size.rows,
                    cols: size.cols,
                });
            }
        });
        let roots = self.ctx.as_ref().map(|c| c.roots.clone());
        let view = cx.new(|cx| {
            let mut v = TerminalView::new(session, rx, on_resize, cx);
            if let Some(r) = roots {
                v.set_roots(r);
            }
            v
        });
        let id = self.next_id;
        self.next_id += 1;
        let sub = cx.subscribe(&view, move |this, _, ev: &TerminalEvent, cx| {
            this.view_event(id, ev, cx)
        });
        self.tabs.push(Tab {
            id,
            kind,
            title,
            program_title: None,
            view,
            pty: slot,
            reservation,
            exited: None,
            started: Instant::now(),
            untrusted,
            reloader,
            reload: None,
            _sub: sub,
        });
        self.active = self.tabs.len() - 1;
        cx.emit(PanelEvent::TabAdded);
        cx.notify();
    }

    fn view_event(&mut self, id: u64, ev: &TerminalEvent, cx: &mut Context<Self>) {
        match ev {
            TerminalEvent::Open(t) => cx.emit(PanelEvent::Open(t.clone())),
            TerminalEvent::Notice(n) => cx.emit(PanelEvent::Notice(n.clone())),
            TerminalEvent::Title(t) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.program_title = (!t.is_empty()).then(|| t.clone());
                    cx.notify();
                }
            }
            TerminalEvent::Ended => self.ended(id, cx),
        }
    }

    /// The PTY closed: collect the exit status off the UI thread, release the build root,
    /// close a shell that exited normally, keep the rest with a banner.
    fn ended(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        if tab.reloader.is_some() {
            cx.emit(PanelEvent::RunEnded(id));
        }
        let (pty, res) = (tab.pty.clone(), tab.reservation.clone());
        let task = cx.background_spawn(async move {
            let exit = match lock(&pty).as_mut() {
                Some(p) => p
                    .process_mut()
                    .wait_timeout(Duration::from_secs(2))
                    .ok()
                    .flatten(),
                None => None,
            };
            if let Some(r) = lock(&res).take() {
                r.finish(exit);
            }
            exit
        });
        cx.spawn(async move |this, cx| {
            let exit = task.await;
            this.update(cx, |this, cx| {
                let Some(i) = this.tabs.iter().position(|t| t.id == id) else {
                    return;
                };
                let text = exit_text(exit);
                let tab = &mut this.tabs[i];
                let quick = tab.started.elapsed() < Duration::from_secs(3);
                if tab.kind == TabKind::Shell && exit == Some(ExitInfo::Code(0)) && !quick {
                    this.close(i, cx);
                    return;
                }
                tab.exited = Some(text.clone().into());
                let banner = format!("\r\n\x1b[2m[process {text}]\x1b[0m\r\n");
                tab.view.update(cx, |v, cx| v.print(banner.as_bytes(), cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Closes tab `i`, stopping its process tree off the UI thread.
    fn close(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(i);
        if tab.reloader.is_some() {
            cx.emit(PanelEvent::RunEnded(tab.id));
        }
        stop_in_background(tab.pty, tab.reservation, cx);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        cx.notify();
    }

    /// Stops every tab (folder change, quit), or only those started with trust
    /// (`trusted_only`: trust was revoked).
    pub fn shutdown(&mut self, trusted_only: bool, cx: &mut Context<Self>) {
        let mut i = 0;
        while i < self.tabs.len() {
            if trusted_only && self.tabs[i].untrusted {
                i += 1;
            } else {
                self.close(i, cx);
            }
        }
        self.pending.clear();
        cx.notify();
    }

    /// Stops the active run configuration (keeps the tab).
    fn stop_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active) {
            stop_in_background(tab.pty.clone(), tab.reservation.clone(), cx);
        }
    }

    /// Runs `cfg` in a new tab (see the module docs). Missing secrets must have been asked
    /// for already ([`SessionSecrets::missing`]).
    /// `+D` for a configuration that boots the app, on OTP 29+, with the setting on
    /// (DBG-09; ADRs 0910, 0911): the user's own flags are kept.
    fn with_debug_flag(
        &self,
        cfg: &RunConfig,
        tc: &Toolchain,
        spec: ide_proc::CommandSpec,
    ) -> ide_proc::CommandSpec {
        use ide_runtime::helper::debug_launch::{self, NoDebug};
        if !boots_app(cfg) {
            return spec;
        }
        let otp = tc.versions.otp.as_ref();
        let wanted = if self.debug_on_launch {
            Ok(())
        } else {
            Err(NoDebug::Setting)
        };
        let plan = debug_launch::plan(wanted, otp.map(|o| o.major), otp.map(|o| o.full.as_str()));
        debug_launch::apply(spec, plan).0
    }

    pub fn run_config(&mut self, cfg: RunConfig, cx: &mut Context<Self>) {
        let Some(ctx) = self.ctx.clone() else {
            return;
        };
        let Some((token, tc)) = ctx.trusted().map(|(t, tc)| (t.clone(), tc.clone())) else {
            cx.emit(PanelEvent::Notice(
                "Run configurations need a trusted folder with a usable toolchain".into(),
            ));
            return;
        };
        let spec = match run_config::command_spec(&cfg, &ctx.root, &tc, &self.secrets) {
            Ok(s) => {
                let s = shell::terminal_env(s, env!("CARGO_PKG_VERSION"));
                self.with_debug_flag(&cfg, &tc, s)
            }
            Err(e) => {
                cx.emit(PanelEvent::Notice(format!("{}: {e}", cfg.name).into()));
                return;
            }
        };
        // A run already in a tab of this name is stopped first (Restart).
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.kind == TabKind::Config(cfg.name.clone()))
        {
            self.close(i, cx);
        }
        let cwd = run_config::cwd_of(&cfg, &ctx.root).unwrap_or_else(|_| ctx.root.clone());
        let reloader = Reloader::for_config(&cfg);
        let mix_env = run_config::mix_env_of(&cfg).map(str::to_owned);
        let job = run_config::job_for(&cfg).map(|(kind, args, until_exit)| {
            let mut req = JobRequest::new(kind, &ctx.root).args(args).cwd(&cwd);
            if let Some(e) = run_config::mix_env_of(&cfg) {
                req = req.mix_env(e);
            }
            (req, until_exit)
        });
        self.pending.push(Pending {
            name: cfg.name.clone(),
            since: Instant::now(),
        });
        cx.notify();
        let size = self.size;
        let name = cfg.name.clone();
        let task = cx.background_spawn(async move {
            let reservation = match job {
                Some((req, until_exit)) => {
                    let r = job_queue()
                        .reserve(&token, &tc, req)
                        .map_err(|e| e.to_string())?;
                    if !r.wait_granted(QUEUE_WAIT) {
                        r.cancel();
                        return Err("the build directory stayed busy (see the Run dock)".to_owned());
                    }
                    Some((r, until_exit))
                }
                None => None,
            };
            match token.spawn_pty(&supervisor(), &spec, size) {
                Ok(p) => {
                    if let Some((r, _)) = &reservation {
                        r.attach_run(p.process().run_id());
                    }
                    Ok((p, reservation))
                }
                Err(e) => {
                    if let Some((r, _)) = reservation {
                        r.cancel();
                    }
                    Err(e.to_string())
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                let still = this.pending.iter().position(|p| p.name == name);
                match (r, still) {
                    (Ok((pty, res)), Some(i)) => {
                        this.pending.remove(i);
                        let until_exit = res.as_ref().is_some_and(|(_, u)| *u);
                        let slot: ResSlot = Arc::new(Mutex::new(res.map(|(r, _)| r)));
                        // IEx and servers give the build root back once booted; Mix
                        // tasks hold it until they exit. Long-running sessions (IEx,
                        // servers) are the app's VMs: their output feeds the reload state.
                        let id = this.next_id;
                        let mut out_tap = (!until_exit)
                            .then(|| this.reload_tx.clone())
                            .flatten()
                            .map(|tx| OutputTap::new(SessionKey::Terminal(id), tx));
                        let tap: Tap = if until_exit {
                            Box::new(|_: &[u8]| {})
                        } else {
                            let s = slot.clone();
                            let mut watch = BootWatch::default();
                            Box::new(move |chunk: &[u8]| {
                                if let Some(t) = out_tap.as_mut() {
                                    t.feed(chunk);
                                }
                                if watch.feed(chunk)
                                    && let Some(r) = lock(&s).take()
                                {
                                    r.finish(None);
                                }
                            })
                        };
                        log::info!("terminal: run configuration `{name}` started");
                        let session = (!until_exit).then_some(reloader);
                        this.add_tab(
                            TabKind::Config(name.clone()),
                            name.clone().into(),
                            pty,
                            Some((tap, slot)),
                            false,
                            session,
                            cx,
                        );
                        if session.is_some() && this.tabs.last().is_some_and(|t| t.id == id) {
                            crate::perf::mark(crate::perf::Phase::RunVmStarted);
                            cx.emit(PanelEvent::RunStarted {
                                tab: id,
                                reloader,
                                mix_env: mix_env.clone(),
                            });
                        }
                    }
                    (Ok((pty, res)), None) => {
                        // Cancelled while queued: stop what started.
                        let slot = Arc::new(Mutex::new(Some(pty)));
                        stop_in_background(slot, Arc::new(Mutex::new(res.map(|(r, _)| r))), cx);
                    }
                    (Err(e), i) => {
                        if let Some(i) = i {
                            this.pending.remove(i);
                        }
                        cx.emit(PanelEvent::Notice(format!("{name}: {e}").into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn tab_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, border, hover, warn) = (
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.list_hover,
            theme.warning,
        );
        let trusted = self.ctx.as_ref().is_some_and(|c| c.trusted().is_some());
        let mut strip = div()
            .h(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .border_b_1()
            .border_color(border)
            .text_small();
        for (i, t) in self.tabs.iter().enumerate() {
            let on = i == self.active;
            let mut label = String::new();
            if matches!(t.kind, TabKind::Config(_)) {
                label.push_str("▶ ");
            }
            label.push_str(&t.title);
            if let Some(p) = &t.program_title {
                label.push_str(" — ");
                label.extend(p.chars().take(40));
            }
            let id = t.id;
            strip = strip.child(
                div()
                    .id(("term-tab", id))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h_full()
                    .cursor_pointer()
                    .text_color(if on { fg } else { muted })
                    .when(on, |d| d.border_b_2().border_color(fg))
                    .hover(move |s| s.bg(hover))
                    .when(t.untrusted, |d| {
                        d.child(div().text_color(warn).child("untrusted"))
                    })
                    .child(label)
                    .when_some(t.reload.as_ref(), |d, st| {
                        d.child(crate::iterate::badge(("term-reload", id), st, cx))
                    })
                    .when(t.exited.is_some(), |d| {
                        d.child(div().text_color(muted).child("(ended)"))
                    })
                    .child(
                        div()
                            .id(("term-close", id))
                            .px_1()
                            .rounded(radius::SM)
                            .hover(move |s| s.bg(border))
                            .child("×")
                            .tooltip(|window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new("Close Terminal")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                    this.close(i, cx);
                                }
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                            this.active = i;
                            let f = this.tabs[i].view.read(cx).focus_handle().clone();
                            window.focus(&f, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        for p in &self.pending {
            strip = strip.child(div().px_2().text_color(muted).child(format!(
                "▶ {} — waiting for the build directory ({} s)",
                p.name,
                p.since.elapsed().as_secs()
            )));
        }
        let active_cfg = self.tabs.get(self.active).and_then(|t| match &t.kind {
            TabKind::Config(n) => Some((n.clone(), t.exited.is_none())),
            TabKind::Shell | TabKind::Git => None,
        });
        strip = strip.child(div().flex_1());
        if let Some(id) = self.active_iex_tab() {
            strip = strip.child(button(
                "term-recompile",
                "Recompile",
                trusted,
                hover,
                border,
                cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Recompile(id))),
            ));
        }
        if let Some((name, running)) = active_cfg {
            strip = strip
                .child(button(
                    "term-stop",
                    "Stop",
                    running,
                    hover,
                    border,
                    cx.listener(|this, _, _, cx| this.stop_active(cx)),
                ))
                .child(button(
                    "term-restart",
                    "Restart",
                    trusted,
                    hover,
                    border,
                    cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Restart(name.clone()))),
                ));
        }
        strip
            .child(button(
                "term-new",
                "+ Terminal",
                self.ctx.is_some(),
                hover,
                border,
                cx.listener(|this, _, _, cx| this.new_shell(cx)),
            ))
            .child(button(
                "term-configs",
                "Run Configurations…",
                self.ctx.is_some(),
                hover,
                border,
                cx.listener(|_, _, _, cx| cx.emit(PanelEvent::ShowConfigs)),
            ))
            .into_any_element()
    }
}

/// Stops a tab's tree and releases its reservation, off the UI thread.
fn stop_in_background(pty: PtySlot, res: ResSlot, cx: &mut Context<TerminalPanel>) {
    cx.background_spawn(async move {
        let p = lock(&pty).take();
        let exit = p.and_then(|mut p| match p.stop(StopOptions::default()) {
            Ok(r) => {
                if !r.remaining.is_empty() {
                    log::warn!("terminal: {} processes left after stop", r.remaining.len());
                }
                r.exit
            }
            Err(e) => {
                log::warn!("terminal: stop failed: {e}");
                None
            }
        });
        if let Some(r) = lock(&res).take() {
            r.finish(exit);
        }
    })
    .detach();
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (hover, border) = (theme.list_hover, theme.border);
        let strip = self.tab_strip(cx);
        let body: AnyElement = match self.tabs.get(self.active) {
            Some(t) => t.view.clone().into_any_element(),
            None => {
                let trusted = self.ctx.as_ref().is_some_and(|c| c.trusted().is_some());
                let text: SharedString = match (&self.ctx, trusted) {
                    (None, _) => "Open a folder to start a terminal.".into(),
                    (Some(_), true) if !self.pending.is_empty() => "Starting…".into(),
                    (Some(_), true) => {
                        "No terminal. Start your shell in the project folder.".into()
                    }
                    (Some(_), false) => "This folder is not trusted. A terminal is your own \
                        shell in the project folder: Iridis runs nothing in it and adds no \
                        toolchain PATH, but your shell's start-up files run as usual (and \
                        their hooks may read files in this folder). Run configurations need \
                        trust."
                        .into(),
                };
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_small()
                    .text_color(muted)
                    .child(text)
                    .when(self.ctx.is_some(), |d| {
                        d.child(div().flex().child(button(
                            "term-start",
                            "Start Terminal",
                            true,
                            hover,
                            border,
                            cx.listener(|this, _, _, cx| this.new_shell(cx)),
                        )))
                    })
                    .into_any_element()
            }
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(strip)
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::boots_app;
    use ide_mix::run_config::{Command, RunConfig};

    fn cfg(command: Command) -> RunConfig {
        RunConfig {
            name: "x".into(),
            command,
            cwd: None,
            env: Vec::new(),
        }
    }

    fn mix(task: &str, args: &[&str]) -> RunConfig {
        cfg(Command::Mix {
            task: task.into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        })
    }

    #[test]
    fn only_configurations_that_boot_the_app_get_plus_d() {
        assert!(boots_app(&mix("phx.server", &[])));
        assert!(boots_app(&mix("run", &["--no-halt"])));
        assert!(!boots_app(&mix("run", &["priv/seeds.exs"])));
        assert!(!boots_app(&mix("test", &[])));
        assert!(!boots_app(&mix("ecto.migrate", &[])));
        assert!(boots_app(&cfg(Command::Iex { args: vec![] })));
        assert!(boots_app(&cfg(Command::Iex {
            args: vec!["phx.server".into()]
        })));
        assert!(!boots_app(&cfg(Command::Iex {
            args: vec!["test".into()]
        })));
        assert!(!boots_app(&cfg(Command::Custom {
            program: "elixir".into(),
            args: vec![]
        })));
    }
}
