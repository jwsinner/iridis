//! Toolchain services of the open project: the project's toolchain, the ExUnit formatter and
//! an Expert session, and the time-to-work markers they end (`ttw.s3`, `ttw.s4`; ADR 0110).
//!
//! **Trust (spec §9.2, G9; ADRs 0131, 0190):** an untrusted project gets only
//! [`static_toolchain`] (declared and found versions, read from files; nothing runs). The
//! executing chain ([`Pipeline`]) can only be started with a [`TrustedProject`], which only
//! the trust store issues (`crate::trust`). Everything blocking (resolution, the formatter
//! compile, Expert's own thread) runs off the UI thread; the UI thread polls the session's
//! event queue on a timer until C-04 integrates the language client properly.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_exunit::Prepared;
use ide_lsp::{
    DownloadConsent, Event, Failure, Location, LspError, Pending, ProvisionError, ProvisionOptions,
    Session, SessionConfig, Status, TextPos,
};
use ide_mix::toolchain::{ElixirProbe, Request, Toolchain};
use ide_mix::{HostEnv, Revocation, TrustedProject};
use ide_proc::Supervisor;

use crate::perf::{self, Phase};
use crate::status;

/// Optional: where Expert binaries are cached (default: `ide_lsp`'s per-user cache).
pub const ENV_EXPERT_CACHE: &str = "IRIDIS_EXPERT_CACHE";

/// The IDE's one process supervisor (its audit log sees every spawn; ADR 0011).
pub fn supervisor() -> Supervisor {
    static SUP: std::sync::OnceLock<Supervisor> = std::sync::OnceLock::new();
    SUP.get_or_init(Supervisor::new).clone()
}

/// The toolchain of an **untrusted** project, from files only: `PATH` lookup and static
/// version declarations (`.tool-versions`, `mise.toml`), no process, no version manager
/// (ADR 0131). Blocking file I/O: call it off the UI thread. `env` is the environment to
/// resolve in ([`HostEnv::current`] in the IDE; tests pass their own).
pub fn static_toolchain(sup: &Supervisor, root: &Path, env: HostEnv) -> Toolchain {
    let mut req = Request::untrusted(root);
    req.env = env;
    let tc = ide_mix::resolve(sup, &req);
    debug_assert_eq!(tc.spawned, 0, "untrusted resolution spawned");
    tc
}

/// Status-bar state for a statically resolved toolchain.
pub fn static_status(tc: &Toolchain) -> status::Toolchain {
    if tc.elixir.is_none() {
        return status::Toolchain::Done(ElixirProbe::NotFound);
    }
    status::Toolchain::Unverified(tc.summary().into())
}

/// How often the session's events are drained before and after Expert answers.
const POLL_STARTING: Duration = Duration::from_millis(20);
const POLL_READY: Duration = Duration::from_millis(250);
/// Pause between definition probes while Expert builds the project (it answers `null` until
/// its engine has compiled the project).
const PROBE_RETRY: Duration = Duration::from_millis(100);

/// The toolchain chain of a **trusted** project, on plain threads so it never waits for the
/// UI thread: resolve; then, in parallel, prepare the ExUnit formatter and start Expert. Each
/// result arrives once on its channel. Started by `prefetch` in `main()` (or by
/// [`ProjectServices::open`] for a folder opened or trusted later). Requires the token: there
/// is no way to start it for an untrusted folder.
pub struct Pipeline {
    /// The resolved toolchain.
    pub toolchain: Receiver<Arc<Toolchain>>,
    /// The formatter (only sent for a usable toolchain).
    pub formatter: Receiver<Result<Prepared, String>>,
    /// The Expert session (only sent for a usable toolchain).
    pub expert: Receiver<Result<(Session, Receiver<Event>), String>>,
}

impl Pipeline {
    /// Starts the chain for the project `token` grants. `consent`: whether Expert may be
    /// downloaded if it is not cached (spec §9.2: downloads are explicit; given only by the
    /// user's answer to the consent prompt, or by the perf switch).
    pub fn start(token: TrustedProject, consent: DownloadConsent) -> Pipeline {
        let (tc_tx, toolchain) = channel();
        let (fmt_tx, formatter) = channel();
        let (ex_tx, expert) = channel();
        let spawned = std::thread::Builder::new()
            .name("iridis-toolchain".into())
            .spawn(move || {
                let sup = supervisor();
                let root = token.root().to_owned();
                perf::mark(Phase::ToolchainResolveStart);
                let tc = Arc::new(ide_mix::resolve(&sup, &Request::trusted(&token)));
                perf::mark(Phase::ToolchainResolveEnd);
                let _ = tc_tx.send(tc.clone());
                if !tc.is_usable() {
                    return;
                }
                let fmt_tc = tc.clone();
                let fmt_sup = sup.clone();
                let _ = std::thread::Builder::new()
                    .name("iridis-exunit-prepare".into())
                    .spawn(move || {
                        let r = match crate::paths::cache_dir() {
                            Some(cache) => {
                                let runner = ide_exunit::ExUnitRunner::new(
                                    fmt_sup,
                                    ide_exunit::FormatterCache::new(cache),
                                );
                                perf::mark(Phase::FormatterPrepareStart);
                                let r = runner.prepare(&fmt_tc).map_err(|e| e.to_string());
                                perf::mark(Phase::FormatterPrepareEnd);
                                r
                            }
                            None => Err("no cache directory".to_owned()),
                        };
                        let _ = fmt_tx.send(r);
                    });
                let expert = ProvisionOptions {
                    cache_root: std::env::var_os(ENV_EXPERT_CACHE)
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from),
                    // Without consent a missing Expert fails with ConsentRequired, and the
                    // workspace asks (ADR 0081); the download is SHA-256 verified.
                    consent,
                    ..ProvisionOptions::default()
                };
                let cfg = SessionConfig::new(root, (*tc).clone(), expert);
                let _ = ex_tx.send(Session::start(&sup, cfg).map_err(|e| e.to_string()));
            });
        if let Err(e) = spawned {
            log::warn!("could not start the toolchain thread: {e}");
        }
        Pipeline {
            toolchain,
            formatter,
            expert,
        }
    }
}

/// Events for the workspace.
pub enum ServicesEvent {
    /// The project's toolchain was resolved, statically (untrusted) or by running it.
    Toolchain(status::Toolchain),
    /// A transient message for the status bar.
    Notice(SharedString),
    /// Expert is not installed and may only be downloaded with the user's consent: ask,
    /// then call [`ProjectServices::grant_download_consent`].
    ExpertConsent {
        /// The pinned version.
        version: SharedString,
        /// What would be downloaded.
        url: SharedString,
    },
}

/// The document Expert is asked about to detect `ttw.s3`.
struct ProbeDoc {
    path: PathBuf,
    text: String,
    pos: TextPos,
}

/// Toolchain-backed services of the open project (see the module docs).
pub struct ProjectServices {
    /// The open project's trust token (`None`: untrusted, nothing runs).
    token: Option<TrustedProject>,
    /// The project's toolchain when untrusted (static facts, for About).
    static_tc: Option<Arc<Toolchain>>,
    /// Whether a missing Expert may be downloaded without asking (perf runs only).
    download_consent: DownloadConsent,
    root: Option<PathBuf>,
    toolchain: Option<Arc<Toolchain>>,
    session: Option<Session>,
    events: Option<Receiver<Event>>,
    probe_doc: Option<ProbeDoc>,
    probe: Option<Pending<Vec<Location>>>,
    next_probe: Option<Instant>,
    expert_status: SharedString,
    formatter_status: SharedString,
    semantic: bool,
    tasks: Vec<Task<()>>,
    poll: Option<Task<()>>,
}

impl EventEmitter<ServicesEvent> for ProjectServices {}

impl ProjectServices {
    /// Services that do nothing until [`open`](Self::open) is called.
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Stop Expert before the process exits (perf runs quit right after their last
        // marker; Session's own drop would not run at exit).
        cx.on_app_quit(|this: &mut Self, _| {
            if let Some(mut s) = this.session.take()
                && !s.stop_and_wait(Duration::from_secs(5))
            {
                log::warn!("Expert did not stop within 5 s");
            }
            async {}
        })
        .detach();
        Self {
            token: None,
            static_tc: None,
            download_consent: DownloadConsent::NotGiven,
            root: None,
            toolchain: None,
            session: None,
            events: None,
            probe_doc: None,
            probe: None,
            next_probe: None,
            expert_status: SharedString::new_static("not started (project not trusted)"),
            formatter_status: SharedString::new_static("—"),
            semantic: false,
            tasks: Vec::new(),
            poll: None,
        }
    }

    /// Lets a missing Expert be downloaded without asking (the perf switch only: the harness
    /// has no one to answer the consent prompt).
    pub fn set_download_consent(&mut self, consent: DownloadConsent) {
        self.download_consent = consent;
    }

    /// The user agreed to download Expert (after [`ServicesEvent::ExpertConsent`]).
    pub fn grant_download_consent(&mut self) {
        if let Some(s) = &self.session {
            self.expert_status = "downloading Expert".into();
            s.grant_download_consent();
        }
    }

    /// The project's trust was revoked (`rev`; its tokens are already dead, so nothing new
    /// can start): stops the owned processes the services hold (Expert), off the UI thread,
    /// and falls back to the untrusted state. Returns how many running processes the
    /// revocation covers (`Revocation::to_stop` over the audit log).
    pub fn revoke(&mut self, rev: &Revocation, cx: &mut Context<Self>) -> usize {
        let to_stop = rev.to_stop(&supervisor().audit());
        log::info!(
            "trust for {} revoked: stopping {} owned process(es) {:?}",
            rev.root.display(),
            to_stop.len(),
            to_stop
        );
        self.tasks.clear();
        self.poll = None;
        self.events = None;
        self.probe = None;
        self.token = None;
        self.toolchain = None;
        self.semantic = false;
        if let Some(mut session) = self.session.take() {
            // Expert (and anything it started) is stopped through the session's handle;
            // ide-lsp spawned it through the (now dead) token, so it is never restarted.
            cx.background_executor()
                .spawn(async move {
                    if !session.stop_and_wait(Duration::from_secs(5)) {
                        log::warn!("Expert did not stop within 5 s after revocation");
                    }
                })
                .detach();
        }
        self.expert_status = "stopped (trust revoked)".into();
        self.formatter_status = "—".into();
        to_stop.len()
    }

    /// Owned processes still running for the open project (the revoke confirmation's count:
    /// runs recorded under its grant, or with a working directory inside it).
    pub fn running_for(&self, preview: Option<&Revocation>) -> usize {
        preview.map_or(0, |r| r.to_stop(&supervisor().audit()).len())
    }

    /// Whether the open project is trusted.
    pub fn trusted(&self) -> bool {
        self.token.as_ref().is_some_and(TrustedProject::is_valid)
    }

    /// Lines for the About/Performance dialog.
    pub fn about(&self) -> Vec<(SharedString, SharedString)> {
        let mut v = vec![(
            "Trust".into(),
            if self.trusted() {
                SharedString::new_static("trusted: the toolchain, Expert and tests may run")
            } else {
                SharedString::new_static("restricted: nothing in this folder runs")
            },
        )];
        if let Some(t) = &self.static_tc {
            v.push((
                "Project toolchain".into(),
                format!("{} (from files, not verified)", t.summary()).into(),
            ));
        }
        if self.trusted() {
            if let Some(t) = &self.toolchain {
                v.push((
                    "Project toolchain".into(),
                    format!(
                        "{} ({} processes, {:.0} ms)",
                        t.summary(),
                        t.spawned,
                        t.elapsed.as_secs_f64() * 1000.0
                    )
                    .into(),
                ));
            }
            v.push(("ExUnit formatter".into(), self.formatter_status.clone()));
            v.push(("Expert".into(), self.expert_status.clone()));
        }
        v
    }

    /// Starts the services for `root`, dropping those of the previous project. With a
    /// `token` (trusted) the executing pipeline runs: `prefetched` if `main()` already
    /// started it for this folder (see `prefetch`), else a new one. Without, only the static
    /// toolchain facts are read (on the background executor; nothing is spawned).
    pub fn open(
        &mut self,
        root: PathBuf,
        token: Option<TrustedProject>,
        prefetched: Option<Pipeline>,
        cx: &mut Context<Self>,
    ) {
        self.root = Some(root.clone());
        self.token = token.filter(|t| t.covers(&root));
        self.static_tc = None;
        self.toolchain = None;
        self.session = None;
        self.events = None;
        self.probe = None;
        self.probe_doc = None;
        self.semantic = false;
        self.poll = None;
        self.tasks.clear();
        let Some(token) = self.token.clone() else {
            self.expert_status = "not started (folder not trusted)".into();
            self.formatter_status = "—".into();
            let task = cx.spawn(async move |this, cx| {
                let tc = cx
                    .background_executor()
                    .spawn(
                        async move { static_toolchain(&supervisor(), &root, HostEnv::current()) },
                    )
                    .await;
                this.update(cx, |this, cx| {
                    log::info!("project toolchain (static, untrusted): {}", tc.summary());
                    cx.emit(ServicesEvent::Toolchain(static_status(&tc)));
                    this.static_tc = Some(Arc::new(tc));
                })
                .ok();
            });
            self.tasks.push(task);
            return;
        };
        self.expert_status = "waiting for the toolchain".into();
        self.formatter_status = "waiting for the toolchain".into();
        let consent = self.download_consent;
        let Pipeline {
            toolchain,
            formatter,
            expert,
        } = prefetched.unwrap_or_else(|| Pipeline::start(token, consent));
        let task = cx.spawn(async move |this, cx| {
            let tc = cx
                .background_executor()
                .spawn(async move { toolchain.recv().ok() })
                .await;
            let Some(tc) = tc else { return };
            this.update(cx, |this, cx| this.toolchain_resolved(tc, cx))
                .ok();
            let prepared = cx
                .background_executor()
                .spawn(async move { formatter.recv().ok() })
                .await;
            if let Some(r) = prepared {
                this.update(cx, |this, cx| this.formatter_prepared(r, cx))
                    .ok();
            }
        });
        self.tasks.push(task);
        let task = cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move { expert.recv().ok() })
                .await;
            if let Some(r) = started {
                this.update(cx, |this, cx| this.expert_started(r, cx)).ok();
            }
        });
        self.tasks.push(task);
    }

    fn toolchain_resolved(&mut self, tc: Arc<Toolchain>, cx: &mut Context<Self>) {
        log::info!(
            "project toolchain: {} ({} processes, {:.0} ms)",
            tc.summary(),
            tc.spawned,
            tc.elapsed.as_secs_f64() * 1000.0
        );
        cx.emit(ServicesEvent::Toolchain(status::Toolchain::Done(
            ElixirProbe::from_toolchain(&tc),
        )));
        self.toolchain = Some(tc.clone());
        if !tc.is_usable() {
            let why = tc.summary();
            log::warn!("toolchain not usable: {why}; no Expert, no test runs");
            self.expert_status = format!("not started: {why}").into();
            self.formatter_status = format!("not prepared: {why}").into();
        }
    }

    /// `ttw.s4`: a `mix test` can start once the toolchain is resolved and the IDE's ExUnit
    /// formatter is compiled for it (ADR 0092).
    fn formatter_prepared(&mut self, r: Result<Prepared, String>, cx: &mut Context<Self>) {
        match r {
            Ok(p) => {
                let what = if p.compiled { "compiled" } else { "cached" };
                let ms = p.elapsed.as_secs_f64() * 1000.0;
                log::info!("ExUnit formatter {what} in {ms:.0} ms");
                self.formatter_status = format!("{what} in {ms:.0} ms").into();
                perf::reached(Phase::FirstRunnable, cx);
            }
            Err(e) => {
                log::warn!("ExUnit formatter: {e}");
                self.formatter_status = format!("failed: {e}").into();
                cx.emit(ServicesEvent::Notice(
                    format!("Test runs unavailable: {e}").into(),
                ));
            }
        }
    }

    fn expert_started(
        &mut self,
        r: Result<(Session, Receiver<Event>), String>,
        cx: &mut Context<Self>,
    ) {
        match r {
            Ok((session, events)) => {
                if let Some(doc) = &self.probe_doc {
                    session.open(&doc.path, 1, doc.text.clone());
                }
                self.session = Some(session);
                self.events = Some(events);
                self.expert_status = "starting".into();
                self.start_polling(cx);
            }
            Err(e) => {
                log::warn!("Expert not started: {e}");
                self.expert_status = format!("not started: {e}").into();
            }
        }
    }

    /// The file `ttw.s3` is probed in (the restored active file) and its text. The probe asks
    /// for the definition of the first call to one of `modules` (project module names, last
    /// segment), else of the first module the file defines.
    pub fn set_probe_document(&mut self, path: &Path, text: &str, modules: &[String]) {
        if !self.trusted() || self.probe_doc.is_some() {
            return;
        }
        let Some(pos) = probe_position(text, modules) else {
            log::info!("ttw.s3: no call or module to probe in {}", path.display());
            return;
        };
        log::info!(
            "ttw.s3: probing definitions at {}:{}:{}",
            path.display(),
            pos.line + 1,
            pos.col + 1
        );
        if let Some(s) = &self.session {
            s.open(path, 1, text.to_owned());
        }
        self.probe_doc = Some(ProbeDoc {
            path: path.to_owned(),
            text: text.to_owned(),
            pos,
        });
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        self.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(period) = this.update(cx, |this, cx| this.poll(cx)) else {
                    break;
                };
                let Some(period) = period else { break };
                cx.background_executor().timer(period).await;
            }
        }));
    }

    /// Drains session events and drives the definition probe. Returns the next poll delay,
    /// or `None` to stop polling.
    fn poll(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let events = self.events.as_ref()?;
        let mut ready = false;
        while let Ok(ev) = events.try_recv() {
            match ev {
                Event::Status(Status::Ready(caps)) => {
                    log::info!(
                        "Expert ready: {} {}",
                        caps.server_name.as_deref().unwrap_or("?"),
                        caps.server_version.as_deref().unwrap_or("")
                    );
                    self.expert_status = "initialized; building the project".into();
                    ready = true;
                }
                Event::Status(Status::Failed(ref f))
                    if let Failure::Provision(ProvisionError::ConsentRequired { version, url }) =
                        &**f =>
                {
                    log::info!("Expert {version} is not installed; asking to download {url}");
                    self.expert_status = "not installed (download not allowed yet)".into();
                    cx.emit(ServicesEvent::ExpertConsent {
                        version: SharedString::new_static(version),
                        url: url.clone().into(),
                    });
                }
                Event::Status(Status::Failed(f)) => {
                    log::warn!("Expert failed: {f}");
                    self.expert_status = format!("failed: {f}").into();
                    cx.emit(ServicesEvent::Notice(format!("Expert failed: {f}").into()));
                }
                Event::Status(Status::Crashed { reason, .. }) => {
                    log::warn!("Expert crashed: {reason}");
                    self.expert_status = format!("crashed: {reason}").into();
                }
                Event::Status(s) => log::debug!("Expert: {s:?}"),
                Event::SemanticReady { since_spawn } => {
                    self.semantic = true;
                    let ms = since_spawn.as_secs_f64() * 1000.0;
                    log::info!("ttw.s3: Expert answered definition {ms:.0} ms after spawn");
                    self.expert_status =
                        format!("answers definitions ({ms:.0} ms after spawn)").into();
                    perf::check_exit(Phase::ExpertReady, cx);
                }
                Event::Progress(p) => log::debug!("Expert progress: {p:?}"),
                Event::Message { text, .. } => log::info!("Expert: {text}"),
                _ => {}
            }
        }
        if ready && self.next_probe.is_none() {
            self.next_probe = Some(Instant::now());
        }
        if !self.semantic {
            self.drive_probe();
        }
        Some(if self.semantic {
            POLL_READY
        } else {
            POLL_STARTING
        })
    }

    fn drive_probe(&mut self) {
        let (Some(session), Some(doc)) = (&self.session, &self.probe_doc) else {
            return;
        };
        if let Some(p) = &mut self.probe {
            let Some(r) = p.try_take() else { return };
            self.probe = None;
            let retry = match r {
                Ok(v) if !v.is_empty() => return, // SemanticReady follows
                Ok(_) | Err(LspError::NotReady | LspError::ServerCrashed | LspError::Timeout) => {
                    PROBE_RETRY
                }
                Err(e) => {
                    log::debug!("definition probe: {e}");
                    Duration::from_secs(1)
                }
            };
            self.next_probe = Some(Instant::now() + retry);
            return;
        }
        if self.next_probe.is_some_and(|t| Instant::now() >= t) {
            self.probe = Some(session.definition(&doc.path, 1, doc.pos));
        }
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Where `ttw.s3` asks Expert for a definition in `text` (see
/// [`ProjectServices::set_probe_document`]). Lines starting with `@`, `#`, `alias`,
/// `import`, `use` and `require` are skipped (types, comments, directives).
pub fn probe_position(text: &str, modules: &[String]) -> Option<TextPos> {
    let mut module_def = None;
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("defmodule ")
            && module_def.is_none()
        {
            let col = line.len() - rest.len();
            module_def = Some(TextPos::new(n as u32, col as u32));
            continue;
        }
        if ["@", "#", "alias ", "import ", "use ", "require "]
            .iter()
            .any(|p| trimmed.starts_with(p))
        {
            continue;
        }
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            // An alias starts with an uppercase letter not preceded by an identifier byte.
            if b[i].is_ascii_uppercase()
                && (i == 0 || !(is_ident_byte(b[i - 1]) || b[i - 1] == b'.'))
            {
                let start = i;
                let mut last_seg = i;
                while i < b.len()
                    && (is_ident_byte(b[i])
                        || (b[i] == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_uppercase()))
                {
                    if b[i] == b'.' {
                        last_seg = i + 1;
                    }
                    i += 1;
                }
                let alias_last = &line[last_seg..i];
                // `Alias.fun(`
                if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_lowercase() {
                    let fun = i + 1;
                    let mut j = fun;
                    while j < b.len() && is_ident_byte(b[j]) {
                        j += 1;
                    }
                    let known = modules
                        .iter()
                        .any(|m| m.rsplit('.').next() == Some(alias_last) || m == &line[start..i]);
                    if j < b.len() && b[j] == b'(' && known {
                        return Some(TextPos::new(n as u32, fun as u32));
                    }
                }
                continue;
            }
            i += 1;
        }
    }
    module_def
}

#[cfg(test)]
mod tests {
    use super::{TextPos, probe_position};

    #[test]
    fn probes_the_first_call_to_a_project_module() {
        let text = "defmodule SampleBank.Account do\n  @spec f() :: Money.t()\n  \
                    def f, do: GenServer.call(x)\n  def g, do: Money.new(0)\nend\n";
        let modules = vec![
            "SampleBank.Money".to_owned(),
            "SampleBank.Account".to_owned(),
        ];
        assert_eq!(probe_position(text, &modules), Some(TextPos::new(3, 19)));
        assert_eq!(&text.lines().nth(3).unwrap()[19..22], "new");
    }

    #[test]
    fn falls_back_to_the_module_name() {
        let text = "# c\ndefmodule A.B do\n  def f, do: :ok\nend\n";
        assert_eq!(probe_position(text, &[]), Some(TextPos::new(1, 10)));
        assert_eq!(probe_position("x = 1\n", &[]), None);
    }
}
