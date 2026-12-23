//! The fast iteration loop in the window (ticket C-10; spec T5; ADRs 0470–0473).
//!
//! Saving never restarts a running VM. The workspace tracks the folder's running sessions
//! (the RUNTIME's run, and TERMINAL tabs running IEx, `phx.server` or another long-running
//! configuration), each with an [`Iteration`]: saves not loaded yet, a recompile in flight,
//! the last outcome. Its badge is drawn in the CONSOLE header or after the tab's title, and
//! a status-bar notice says when the running app has picked up a change.
//!
//! - **Mix's compile notifications** (`ide_runtime::mix_events::Listener`) start with the
//!   first session and end with the last: one loopback socket and a thread blocked in
//!   `accept`, nothing on the open path or the keystroke path. A notification whose OS pid
//!   is a session's VM means that VM has loaded the modules (the Phoenix code reloader on a
//!   request, IEx's `recompile`); any other pid is a compile elsewhere.
//! - **Console output** (compile start, compile errors, IEx's `:ok`/`:noop`/`:error`) comes
//!   from the sessions' reader threads through [`crate::iterate::OutputTap`].
//! - **Recompile** (palette, CONSOLE and TERMINAL buttons) types `recompile` into the IEx
//!   session only when its prompt is idle (`ide_mix::reload::prompt_state`); otherwise it
//!   says why and types nothing. Trusted folders only (an untrusted folder runs no session).
//! - **The `s2f.app` perf driver** (`IRIDIS_PERF_APP`, ADR 0472).

use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_mix::reload::{
    self, Applied, Iteration, Level, PromptState, RECOMPILE_INPUT, Reloader, Status,
};
use ide_runtime::mix_events::{Listener, MixEvent, Received, build_keys};

use super::Workspace;
use super::lsp_ui::Bottom;
use crate::iterate::{Incoming, SessionKey, Sink};
use crate::perf::{self, Phase};

/// One tracked session.
struct Tracked {
    key: SessionKey,
    /// Its `MIX_ENV` (which build directory's notifications are its own).
    env: String,
    iter: Iteration,
    /// The status last drawn.
    shown: Option<Status>,
}

/// Where the `s2f.app` perf driver is (ADR 0472).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Driver {
    #[default]
    Idle,
    /// `mix deps.get` through the queue (the scenario's first run).
    Deps,
    /// The Run is booting.
    Booting,
    /// Waiting for the server to answer, then for Expert to settle.
    Waiting,
    /// The edit is typed and being saved; a thread makes the request once it is on disk,
    /// and `marker` must appear in the response.
    Requested {
        marker: String,
    },
    Done,
}

/// The workspace's iteration state.
pub(super) struct IterateUi {
    /// Given to the RUNTIME service and the TERMINAL panel for their output taps.
    pub tx: Sink,
    sessions: Vec<Tracked>,
    listener: Option<Listener>,
    /// The listener's keys (`Received::key` indexes them) and each key's `MIX_ENV`.
    keys: Vec<(String, String)>,
    /// Bumped when the folder changes: late listeners of an older folder are dropped.
    serial: u64,
    driver: Driver,
    _drain: Task<()>,
}

impl IterateUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> IterateUi {
        let (tx, rx) = async_channel::unbounded::<Incoming>();
        let drain = cx.spawn_in(window, async move |this, cx| {
            while let Ok(m) = rx.recv().await {
                let alive = this
                    .update_in(cx, |this, window, cx| this.iterate_incoming(m, window, cx))
                    .is_ok();
                if !alive {
                    break;
                }
            }
        });
        IterateUi {
            tx,
            sessions: Vec::new(),
            listener: None,
            keys: Vec::new(),
            serial: 0,
            driver: Driver::Idle,
            _drain: drain,
        }
    }
}

/// `MIX_ENV` of a session started without one (the IDE's own environment, else dev).
fn default_env() -> String {
    std::env::var("MIX_ENV")
        .ok()
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "dev".to_owned())
}

impl Workspace {
    /// The RUNTIME's run started: track it (the command says how it reloads).
    pub(super) fn iterate_runtime_started(&mut self, cx: &mut Context<Self>) {
        let svc = self.runtime.service.read(cx);
        let Some(slot) = svc.slot.as_ref() else {
            return;
        };
        let words: Vec<&str> = slot.command.split_whitespace().collect();
        let (iex, args): (bool, &[&str]) = match words.as_slice() {
            ["iex", "-S", "mix", rest @ ..] => (true, rest),
            ["mix", rest @ ..] => (false, rest),
            _ => (false, &[]),
        };
        let reloader = Reloader::for_command(iex, args, None);
        let key = SessionKey::Runtime(slot.serial);
        self.iterate_track(key, reloader, default_env(), cx);
    }

    /// A TERMINAL tab's run configuration started.
    pub(super) fn iterate_terminal_started(
        &mut self,
        tab: u64,
        reloader: Reloader,
        env: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.iterate_track(
            SessionKey::Terminal(tab),
            reloader,
            env.unwrap_or_else(default_env),
            cx,
        );
    }

    fn iterate_track(
        &mut self,
        key: SessionKey,
        reloader: Reloader,
        env: String,
        cx: &mut Context<Self>,
    ) {
        self.iterate.sessions.retain(|s| s.key != key);
        self.iterate.sessions.push(Tracked {
            key,
            env: env.clone(),
            iter: Iteration::new(reloader),
            shown: None,
        });
        self.iterate_listen(&env, cx);
        self.iterate_refresh(cx);
    }

    /// A session ended (its tab closed, its VM exited).
    pub(super) fn iterate_untrack(&mut self, key: SessionKey, cx: &mut Context<Self>) {
        let before = self.iterate.sessions.len();
        self.iterate.sessions.retain(|s| s.key != key);
        if before != self.iterate.sessions.len() {
            if let SessionKey::Runtime(_) = key {
                self.runtime
                    .console
                    .update(cx, |c, cx| c.set_reload(None, cx));
            }
            if self.iterate.sessions.is_empty() {
                self.iterate_stop_listening(cx);
            }
        }
    }

    /// The RUNTIME's run changed: forget it once its VM is gone.
    pub(super) fn iterate_runtime_changed(&mut self, cx: &mut Context<Self>) {
        let svc = self.runtime.service.read(cx);
        let live = svc.slot.as_ref().filter(|s| s.alive()).map(|s| s.serial);
        let gone: Vec<SessionKey> = self
            .iterate
            .sessions
            .iter()
            .filter_map(|s| match s.key {
                SessionKey::Runtime(serial) if Some(serial) != live => Some(s.key),
                _ => None,
            })
            .collect();
        for k in gone {
            self.iterate_untrack(k, cx);
        }
    }

    /// The folder changes, or trust was revoked: the sessions are stopped elsewhere; their
    /// state and the listener go.
    pub(super) fn iterate_folder_closed(&mut self, cx: &mut Context<Self>) {
        self.iterate.serial += 1;
        self.iterate.sessions.clear();
        self.runtime
            .console
            .update(cx, |c, cx| c.set_reload(None, cx));
        self.iterate_stop_listening(cx);
        if !matches!(self.iterate.driver, Driver::Idle) {
            self.iterate.driver = Driver::Done;
        }
    }

    /// Subscribes to Mix's notifications for `env`'s build directory (added to those
    /// already listened to; off the UI thread).
    fn iterate_listen(&mut self, env: &str, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let bp = std::env::var("MIX_BUILD_PATH").ok();
        let br = std::env::var("MIX_BUILD_ROOT").ok();
        let new: Vec<String> = build_keys(&root, env, bp.as_deref(), br.as_deref())
            .into_iter()
            .filter(|k| !self.iterate.keys.iter().any(|(have, _)| have == k))
            .collect();
        if new.is_empty() && self.iterate.listener.is_some() {
            return;
        }
        let mut keys = self.iterate.keys.clone();
        keys.extend(new.into_iter().map(|k| (k, env.to_owned())));
        self.iterate.keys = keys.clone();
        let tx = self.iterate.tx.clone();
        let serial = self.iterate.serial;
        let task = cx.background_spawn(async move {
            let names: Vec<String> = keys.iter().map(|(k, _)| k.clone()).collect();
            Listener::start(&names, move |r: Received| {
                let _ = tx.try_send(Incoming::Mix(r));
            })
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| match r {
                Ok(l) if this.iterate.serial == serial => {
                    log::info!(
                        "iterate: listening for Mix compile events on port {} ({} keys)",
                        l.port(),
                        this.iterate.keys.len()
                    );
                    if let Some(old) = this.iterate.listener.replace(l) {
                        cx.background_spawn(async move { drop(old) }).detach();
                    }
                }
                Ok(l) => {
                    cx.background_spawn(async move { drop(l) }).detach();
                }
                Err(e) => log::warn!(
                    "iterate: no Mix compile events ({e}); reload state from the console only"
                ),
            })
            .ok();
        })
        .detach();
    }

    fn iterate_stop_listening(&mut self, cx: &mut Context<Self>) {
        self.iterate.keys.clear();
        if let Some(l) = self.iterate.listener.take() {
            cx.background_spawn(async move { drop(l) }).detach();
        }
    }

    /// A file was saved (its write finished at `written`): every session's pending
    /// changes.
    pub(super) fn iterate_saved(
        &mut self,
        path: &std::path::Path,
        written: Instant,
        cx: &mut Context<Self>,
    ) {
        if self.iterate.sessions.is_empty() {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let kind = reload::save_kind(&root, path);
        for s in &mut self.iterate.sessions {
            s.iter.saved(kind, written);
        }
        self.iterate_refresh(cx);
    }

    fn iterate_incoming(&mut self, m: Incoming, window: &mut Window, cx: &mut Context<Self>) {
        match m {
            Incoming::Mix(r) => self.iterate_mix(r, window, cx),
            Incoming::Output(key, ev, at) => {
                if let Some(s) = self.iterate.sessions.iter_mut().find(|s| s.key == key)
                    && s.iter.output(&ev, at)
                {
                    self.iterate_refresh(cx);
                }
            }
        }
    }

    fn iterate_mix(&mut self, r: Received, window: &mut Window, cx: &mut Context<Self>) {
        let MixEvent::ModulesCompiled(m) = &r.event else {
            return;
        };
        let Some((_, env)) = self.iterate.keys.get(r.key).cloned() else {
            return;
        };
        let pid = m.os_pid.unwrap_or(0);
        let modules = m.module_count();
        // Breakpoint modules are re-instrumented now, not at the engine's next tick (DBG-10).
        self.debug.service.update(cx, |s, cx| s.modules_changed(cx));
        log::info!(
            "iterate: Mix compiled {modules} module(s) of {:?} in OS process {pid} ({env})",
            m.app
        );
        let mut reflected = None;
        let keys: Vec<SessionKey> = self
            .iterate
            .sessions
            .iter()
            .filter(|s| s.env == env)
            .map(|s| s.key)
            .collect();
        for key in keys {
            let own = pid != 0 && self.session_owns_pid(key, pid, cx);
            let Some(s) = self.iterate.sessions.iter_mut().find(|s| s.key == key) else {
                continue;
            };
            if let Applied::Loaded { after_save } = s.iter.compiled(own, modules, r.at) {
                reflected = Some((key, after_save));
            }
        }
        self.iterate_refresh(cx);
        if let Some((key, after)) = reflected {
            log::info!(
                "iterate: {key:?} loaded the change{}",
                after.map_or(String::new(), |d| format!(
                    " {:.1} ms after the save",
                    d.as_secs_f64() * 1e3
                ))
            );
            self.iterate_driver_compiled(r.at, window, cx);
        }
    }

    fn session_owns_pid(&self, key: SessionKey, pid: u32, cx: &App) -> bool {
        match key {
            SessionKey::Runtime(serial) => self.runtime.service.read(cx).owns_pid(serial, pid),
            SessionKey::Terminal(id) => self.terminal.panel.read(cx).owns_pid(id, pid),
        }
    }

    /// Draws every session's state where it changed; a notice when one loaded a change or
    /// failed to compile.
    /// The badge shown for the RUNTIME run `serial` (the journey probe; ADR 0620).
    pub(super) fn iterate_badge(&self, serial: u64) -> Option<String> {
        self.iterate
            .sessions
            .iter()
            .find(|s| matches!(s.key, SessionKey::Runtime(k) if k == serial))
            .map(|s| s.iter.status().badge)
    }

    fn iterate_refresh(&mut self, cx: &mut Context<Self>) {
        let mut notices: Vec<SharedString> = Vec::new();
        // The RUNTIME run's compile failed or recovered: its notice over CONSOLE (O-02).
        let mut recompile: Option<bool> = None;
        for i in 0..self.iterate.sessions.len() {
            let st = self.iterate.sessions[i].iter.status();
            if self.iterate.sessions[i].shown.as_ref() == Some(&st) {
                continue;
            }
            let was = self.iterate.sessions[i]
                .shown
                .as_ref()
                .map_or(Level::Idle, |s| s.level);
            if st.level != was && matches!(st.level, Level::Ok | Level::Error) {
                notices.push(st.detail.clone().into());
                if matches!(self.iterate.sessions[i].key, SessionKey::Runtime(_)) {
                    recompile = Some(st.level == Level::Error);
                }
            }
            let s = &mut self.iterate.sessions[i];
            s.shown = Some(st.clone());
            let recompiles = s.iter.reloader.recompiles();
            match s.key {
                SessionKey::Runtime(_) => self
                    .runtime
                    .console
                    .update(cx, |c, cx| c.set_reload(Some((st, recompiles)), cx)),
                SessionKey::Terminal(id) => self
                    .terminal
                    .panel
                    .update(cx, |p, cx| p.set_reload(id, Some(st), cx)),
            }
        }
        for n in notices {
            self.status.update(cx, |s, cx| s.notice(n, cx));
        }
        if let Some(failed) = recompile {
            self.suspect_recompile_failed(failed, cx);
        }
    }

    /// The session Recompile goes to: the IEx tab or CONSOLE shown, else the only (first)
    /// IEx session.
    fn recompile_target(&self, cx: &App) -> Option<SessionKey> {
        let iex = |k: SessionKey| {
            self.iterate
                .sessions
                .iter()
                .any(|s| s.key == k && s.iter.reloader.recompiles())
        };
        if self.lsp_ui.bottom == Some(Bottom::Terminal)
            && let Some(id) = self.terminal.panel.read(cx).active_iex_tab()
        {
            return Some(SessionKey::Terminal(id));
        }
        if self.lsp_ui.bottom == Some(Bottom::Console)
            && let Some(k) = self
                .iterate
                .sessions
                .iter()
                .map(|s| s.key)
                .find(|k| matches!(k, SessionKey::Runtime(_)))
                .filter(|k| iex(*k))
        {
            return Some(k);
        }
        self.iterate
            .sessions
            .iter()
            .find(|s| s.iter.reloader.recompiles())
            .map(|s| s.key)
    }

    /// Recompile (`target`: a button's session; `None`: see [`Self::recompile_target`]).
    pub(super) fn recompile(&mut self, target: Option<SessionKey>, cx: &mut Context<Self>) {
        if !self.trust_ui.trusted {
            self.status.update(cx, |s, cx| {
                s.notice("Recompile needs a trusted folder".into(), cx)
            });
            return;
        }
        let Some(key) = target.or_else(|| self.recompile_target(cx)) else {
            self.status.update(cx, |s, cx| {
                s.notice(
                    "No IEx session is running: Run in IEx (or a run configuration with IEx) first"
                        .into(),
                    cx,
                )
            });
            return;
        };
        let session = match key {
            SessionKey::Terminal(id) => self.terminal.panel.read(cx).session_of(id, cx),
            SessionKey::Runtime(serial) => {
                let svc = self.runtime.service.read(cx);
                svc.slot
                    .as_ref()
                    .filter(|s| s.serial == serial && s.alive())
                    .and_then(|s| match &s.console {
                        crate::runtime_ui::ConsoleData::Term { session, .. } => {
                            Some(session.clone())
                        }
                        crate::runtime_ui::ConsoleData::Log(_) => None,
                    })
            }
        };
        let Some(session) = session else {
            self.status.update(cx, |s, cx| {
                s.notice("That IEx session has ended".into(), cx)
            });
            return;
        };
        let (row, col) = session.emu().lock().cursor_line();
        let why: Option<&str> = match reload::prompt_state(&row, Some(col)) {
            PromptState::Idle => None,
            PromptState::HasInput => Some(
                "IEx has unsent input: Recompile types nothing (clear the line or press Enter first)",
            ),
            PromptState::Continuation => Some(
                "IEx is in the middle of an expression: Recompile types nothing (finish it or press Ctrl+C)",
            ),
            PromptState::NotPrompt => Some(
                "IEx is busy (no `iex(N)>` prompt): Recompile types nothing; try again at the prompt",
            ),
        };
        if let Some(why) = why {
            log::info!("iterate: Recompile not sent: {why} (cursor row {row:?}, column {col})");
            self.status.update(cx, |s, cx| s.notice(why.into(), cx));
            return;
        }
        session.send(RECOMPILE_INPUT.to_vec());
        perf::mark(Phase::AppReloadRequested);
        if let Some(s) = self.iterate.sessions.iter_mut().find(|s| s.key == key) {
            s.iter.recompile_sent(Instant::now());
        }
        self.iterate_refresh(cx);
    }

    // ---- The s2f.app perf driver (IRIDIS_PERF_APP; ADR 0472) ---------------------------

    /// Starts the driver once the folder is trusted, its toolchain usable and the file
    /// visible: `mix deps.get` if `deps/` is missing, then Run.
    pub(super) fn maybe_drive_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !perf::app_driver() || self.iterate.driver != Driver::Idle {
            return;
        }
        let Ok((token, toolchain)) = self.services.read(cx).mix_context() else {
            return;
        };
        let (Some(root), true) = (self.root.clone(), self.ttw.s1_marked) else {
            // Not yet: look again shortly.
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                this.update_in(cx, |this, window, cx| this.maybe_drive_app(window, cx))
                    .ok();
            })
            .detach();
            return;
        };
        if root.join("deps").is_dir() {
            log::info!("perf: app driver: starting the Run");
            self.iterate.driver = Driver::Booting;
            self.run_app(crate::runtime_ui::RunKind::Run, window, cx);
            return;
        }
        log::info!("perf: app driver: `mix deps.get` first (no deps/)");
        self.iterate.driver = Driver::Deps;
        let task = cx.background_spawn(async move {
            let req = ide_mix::jobs::JobRequest::new(ide_mix::jobs::JobKind::DepsGet, &root)
                .origin(ide_mix::jobs::Origin::User);
            crate::services::job_queue()
                .submit(&token, &toolchain, req)
                .ok()
                .and_then(|h| h.wait(Duration::from_secs(600)))
                .is_some()
        });
        cx.spawn_in(window, async move |this, cx| {
            let ok = task.await;
            this.update_in(cx, |this, window, cx| {
                log::info!("perf: app driver: deps.get done ({ok}); starting the Run");
                this.iterate.driver = Driver::Booting;
                this.run_app(crate::runtime_ui::RunKind::Run, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The Run's app started: wait for the server and Expert, then edit and save.
    pub(super) fn iterate_runtime_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.iterate.driver != Driver::Booting {
            return;
        }
        self.iterate.driver = Driver::Waiting;
        let port = app_port();
        let probe = cx.background_spawn(async move {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(120) {
                if matches!(http_get(port, "/products"), Ok((200, _))) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            false
        });
        cx.spawn_in(window, async move |this, cx| {
            if !probe.await {
                log::warn!("perf: app driver: the server never answered on port {port}");
                return;
            }
            // Steady state, as a user saves while working: Expert has settled (a minute at
            // most), like the s2f.test driver (ADR 0275).
            let t0 = Instant::now();
            loop {
                let settled = this
                    .update(cx, |this, cx| this.expert_settled(cx))
                    .unwrap_or(true);
                if settled || t0.elapsed() > Duration::from_secs(60) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let marker = format!("c10x{}", std::process::id());
            let path = this
                .update_in(cx, |this, window, cx| {
                    this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                    this.editors.read(cx).active().map(|t| t.path.clone())
                })
                .ok()
                .flatten();
            let Some(path) = path else {
                log::warn!("perf: app driver: no active file to edit");
                return;
            };
            log::info!(
                "perf: app driver: typing `{marker}` at the top of {}",
                path.display()
            );
            // Outside the workspace's update: dispatching may draw the window.
            cx.update(|window, cx| {
                window.dispatch_keystroke(Keystroke::parse("ctrl-home").expect("key"), cx);
                for ch in marker.chars() {
                    if let Some(ks) = key_name(ch).and_then(|k| Keystroke::parse(k).ok()) {
                        window.dispatch_keystroke(ks, cx);
                    }
                }
                window.dispatch_keystroke(Keystroke::parse("space").expect("key"), cx);
            })
            .ok();
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            // The browser's request follows the file on disk (Phoenix's watcher, then
            // LiveReload), not the IDE's `Saved` event: a thread watches the file and makes
            // the request as soon as the edit is there.
            let (tx, rx) = async_channel::bounded(1);
            let watch_path = path.clone();
            let watch_marker = marker.clone();
            let port = app_port();
            let spawned = std::thread::Builder::new()
                .name("iridis-perf-app".into())
                .spawn(move || {
                    let _ = tx.send_blocking(request_after_write(&watch_path, &watch_marker, port));
                });
            if let Err(e) = spawned {
                log::warn!("perf: app driver: no watcher thread: {e}");
                return;
            }
            this.update_in(cx, |this, window, cx| {
                this.iterate.driver = Driver::Requested {
                    marker: marker.clone(),
                };
                this.editors.update(cx, |e, cx| e.save_active(window, cx));
            })
            .ok();
            let r = rx.recv().await;
            this.update(cx, |_, cx| match r {
                Ok(Ok((200, body))) if body.contains(&marker) => {
                    log::info!("perf: app driver: the response shows `{marker}`");
                    perf::reached(Phase::AppResponseOk, cx);
                }
                Ok(Ok((code, _))) => {
                    log::warn!("perf: app driver: HTTP {code} without `{marker}`")
                }
                Ok(Err(e)) => log::warn!("perf: app driver: request failed: {e}"),
                Err(_) => log::warn!("perf: app driver: the watcher thread ended"),
            })
            .ok();
        })
        .detach();
    }

    fn expert_settled(&self, cx: &App) -> bool {
        use crate::lsp::ExpertState as E;
        let client = self.services.read(cx).client();
        let c = client.borrow();
        matches!(
            c.state(),
            E::Ready | E::Failed(_) | E::Off(_) | E::NeedsConsent
        ) || matches!(
            c.state(),
            E::Crashed {
                restart_in: None,
                ..
            }
        )
    }

    /// The session's VM loaded the change: `app.compiled` at the notification's arrival,
    /// `save.app_reflected` once the frame showing it was drawn.
    fn iterate_driver_compiled(
        &mut self,
        at: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !perf::app_driver() || !matches!(self.iterate.driver, Driver::Requested { .. }) {
            return;
        }
        self.iterate.driver = Driver::Done;
        ide_perf::mark_at(Phase::AppCompiled, at);
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, cx| perf::reached(Phase::AppReflected, cx));
        });
        cx.notify();
    }
}

/// The key that types `ch` (lower-case letters and digits; the driver's marker).
fn key_name(ch: char) -> Option<&'static str> {
    const KEYS: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
    let i = KEYS.find(ch)?;
    KEYS.get(i..i + 1)
}

/// Perf driver: waits (≤ 10 s) until `path` contains `marker`, then marks
/// [`Phase::AppReloadRequested`] and makes the request a browser's live reload would make.
fn request_after_write(
    path: &std::path::Path,
    marker: &str,
    port: u16,
) -> std::io::Result<(u16, String)> {
    let t0 = Instant::now();
    while !std::fs::read_to_string(path).is_ok_and(|t| t.contains(marker)) {
        if t0.elapsed() > Duration::from_secs(10) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the edit never reached the disk",
            ));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    perf::mark(Phase::AppReloadRequested);
    http_get(port, "/products")
}

/// The perf driver's server port (`PORT`, as the fixture's `config/dev.exs` reads it).
fn app_port() -> u16 {
    std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(4000)
}

/// A plain HTTP/1.0 GET on 127.0.0.1 (perf driver only): status and body.
fn http_get(port: u16, path: &str) -> std::io::Result<(u16, String)> {
    use std::io::{Read as _, Write as _};
    let mut s = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(2),
    )?;
    s.set_read_timeout(Some(Duration::from_secs(60)))?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")?;
    let mut out = Vec::new();
    s.read_to_end(&mut out)?;
    let text = String::from_utf8_lossy(&out).into_owned();
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    Ok((code, text))
}
