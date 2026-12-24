//! Toolchain services of the open project: the project's toolchain, the ExUnit formatter and
//! an Expert session, and the time-to-work markers they end (`ttw.s3`, `ttw.s4`; ADR 0110).
//!
//! **Trust (spec §9.2, G9; ADRs 0131, 0190):** an untrusted project gets only
//! [`static_toolchain`] (declared and found versions, read from files; nothing runs). The
//! executing chain ([`Pipeline`]) can only be started with a [`TrustedProject`], which only
//! the trust store issues (`crate::trust`). Everything blocking (resolution, the formatter
//! compile, Expert's own thread) runs off the UI thread. The session's waker posts to a
//! bounded(1) channel; the UI thread drains the session's events (and delivers request
//! results to [`crate::lsp::Client`]) only when woken (C-04, ADR 0241): no polling timer.
//!
//! **Application model (C-02; ADRs 0132–0135, 0192):** every open folder gets the
//! provisional model from files ([`files::detect`], off the UI thread) at once; a trusted one
//! then gets the probed model (the probe runs on the pipeline thread right after the
//! toolchain resolves, beside the formatter and Expert). Changes that matter
//! ([`reprobe::trigger`]: `mix.exs`, `mix.lock`, config, app directories, toolchain
//! declarations) re-probe after a quiet period ([`reprobe::Debouncer`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_exunit::Prepared;
use ide_lsp::{
    DownloadConsent, Event, Failure, FileDiagnostics, Location, LspError, MessageLevel, Pending,
    ProvisionError, ProvisionOptions, Session, SessionConfig, Status, TextPos,
};
use ide_mix::jobs::{BackgroundId, JobQueue};
use ide_mix::project::probe::{self, ProbeOptions};
use ide_mix::project::reprobe::{self, Debouncer, Trigger};
use ide_mix::project::{FileModeReason, Origin, ProbeError, ProjectModel, files};
use ide_mix::toolchain::{ElixirProbe, Request, Toolchain};
use ide_mix::{HostEnv, Revocation, TrustedProject};
use ide_proc::Supervisor;

use crate::lsp::{self, ExpertState};
use crate::perf::{self, Phase};
use crate::status;

/// Optional: where Expert binaries are cached (default: `ide_lsp`'s per-user cache).
pub const ENV_EXPERT_CACHE: &str = "IRIDIS_EXPERT_CACHE";

/// The IDE's one process supervisor (its audit log sees every spawn; ADR 0011).
pub fn supervisor() -> Supervisor {
    static SUP: std::sync::OnceLock<Supervisor> = std::sync::OnceLock::new();
    SUP.get_or_init(Supervisor::new).clone()
}

/// The IDE's one Mix job queue (C-05, ADR 0170), on the one supervisor. GUI Mix commands
/// and test runs will submit or reserve through it (follow-up); today it holds Expert as
/// the background work that yields to user builds, and revocation ends its jobs first.
pub fn job_queue() -> JobQueue {
    static QUEUE: std::sync::OnceLock<JobQueue> = std::sync::OnceLock::new();
    QUEUE.get_or_init(|| JobQueue::new(supervisor())).clone()
}

/// The toolchain of an **untrusted** project, from files only: `PATH` lookup and static
/// version declarations (`.tool-versions`, `mise.toml`), no process, no version manager
/// (ADR 0131). Blocking file I/O: call it off the UI thread. `env` is the environment to
/// resolve in ([`HostEnv::current`] in the IDE; tests pass their own).
pub fn static_toolchain(sup: &Supervisor, root: &Path, env: HostEnv) -> Toolchain {
    let mut req = Request::untrusted(root);
    req.env = env;
    let tc = resolve_toolchain(sup, &req);
    debug_assert_eq!(tc.spawned, 0, "untrusted resolution spawned");
    tc
}

/// Resolves a project's toolchain (ADR 0051), falling back to a pair in the official
/// installer's directory (`~/.elixir-install`, where Iridis installs; ADR 0385) when nothing
/// usable is found otherwise. The fallback reads files only; it costs nothing when the first
/// resolution is usable. Blocking: call it off the UI thread.
pub fn resolve_toolchain(sup: &Supervisor, req: &Request) -> Toolchain {
    let layout = ide_toolchain::Layout::from_env(&req.env);
    ide_toolchain::resolve::resolve(sup, req, layout.as_ref())
}

/// Status-bar state for a statically resolved toolchain.
pub fn static_status(tc: &Toolchain) -> status::Toolchain {
    if tc.elixir.is_none() {
        return status::Toolchain::Done(ElixirProbe::NotFound);
    }
    status::Toolchain::Unverified(tc.summary().into())
}

/// Options for the project probe: its script and compiled module live in the per-user cache
/// (`<IRIDIS_DATA_DIR>/cache/probe` when the override is set, so tests and perf runs keep
/// their own).
pub fn probe_options() -> ProbeOptions {
    let cache_dir = match std::env::var_os(crate::paths::ENV_DATA_DIR).filter(|v| !v.is_empty()) {
        Some(d) => Some(PathBuf::from(d).join("cache").join("probe")),
        None => probe::default_cache_dir(),
    };
    ProbeOptions {
        cache_dir,
        ..ProbeOptions::default()
    }
}

/// The probe for `token`'s project with `tc`, timed and logged. Blocking.
fn run_probe(
    sup: &Supervisor,
    token: &TrustedProject,
    tc: &Toolchain,
) -> Result<ProjectModel, ProbeError> {
    if !tc.is_usable() {
        return Err(ProbeError::NoElixir);
    }
    let r = probe::run(sup, token, tc, &probe_options());
    match &r {
        Ok(m) => {
            let f = m.probe.as_ref();
            log::info!(
                "project probe: {} app(s), MIX_ENV={} in {:.0} ms (eval {:.0} ms, module {})",
                m.apps.len(),
                f.map_or("?", |f| f.mix_env.as_str()),
                f.map_or(0.0, |f| f.elapsed.as_secs_f64() * 1000.0),
                f.map_or(0.0, |f| f.eval.as_secs_f64() * 1000.0),
                if f.is_some_and(|f| f.beam_cached) {
                    "cached"
                } else {
                    "compiled"
                }
            );
        }
        Err(e) => log::warn!("project probe failed: {e}"),
    }
    r
}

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
    pub expert: Receiver<Result<(Session, Receiver<Event>), NotStarted>>,
    /// The project probe's answer (not sent when the root has no `mix.exs`).
    pub model: Receiver<Result<ProjectModel, ProbeError>>,
    /// Woken (coalesced) whenever the session has delivered an event or a result.
    pub wake: async_channel::Receiver<()>,
    /// The same channel's sender (timers wake the drain with it).
    pub wake_tx: async_channel::Sender<()>,
}

/// Why the pipeline did not start Expert.
#[derive(Debug)]
pub enum NotStarted {
    /// It could not start.
    Failed(String),
    /// The folder has no `mix.exs` but holds Mix projects below it (ELS-01, ADR 1085): Expert
    /// at the folder would know none of them. The project view offers to open one.
    MixProjectsBelow(usize),
}

impl Pipeline {
    /// Starts the chain for the project `token` grants. `consent`: whether Expert may be
    /// downloaded if it is not cached (spec §9.2: downloads are explicit; given only by the
    /// user's answer to the consent prompt, or by the perf switch).
    pub fn start(token: TrustedProject, consent: DownloadConsent) -> Pipeline {
        let (tc_tx, toolchain) = channel();
        let (fmt_tx, formatter) = channel();
        let (ex_tx, expert) = channel();
        let (model_tx, model) = channel();
        let (wake_tx, wake) = async_channel::bounded(1);
        let waker_tx = wake_tx.clone();
        let spawned = std::thread::Builder::new()
            .name("iridis-toolchain".into())
            .spawn(move || {
                let sup = supervisor();
                let root = token.root().to_owned();
                perf::mark(Phase::ToolchainResolveStart);
                let tc = Arc::new(resolve_toolchain(&sup, &Request::trusted(&token)));
                perf::mark(Phase::ToolchainResolveEnd);
                let _ = tc_tx.send(tc.clone());
                let has_mix = root.join("mix.exs").is_file();
                // Bounded (three levels, 2000 folders) and only for a folder without mix.exs.
                let below = if has_mix {
                    0
                } else {
                    files::mix_roots_below(&root).len()
                };
                if !tc.is_usable() {
                    if has_mix {
                        let _ = model_tx.send(Err(ProbeError::NoElixir));
                    }
                    return;
                }
                if has_mix {
                    let (p_sup, p_tc, p_token) = (sup.clone(), tc.clone(), token.clone());
                    let _ = std::thread::Builder::new()
                        .name("iridis-project-probe".into())
                        .spawn(move || {
                            let _ = model_tx.send(run_probe(&p_sup, &p_token, &p_tc));
                        });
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
                if below > 0 {
                    let _ = ex_tx.send(Err(NotStarted::MixProjectsBelow(below)));
                    return;
                }
                let expert = ProvisionOptions {
                    cache_root: std::env::var_os(ENV_EXPERT_CACHE)
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from),
                    // Without consent a missing Expert fails with ConsentRequired, and the
                    // workspace asks (ADR 0081); the download is SHA-256 verified.
                    consent,
                    ..ProvisionOptions::default()
                };
                let mut cfg = SessionConfig::new(root, (*tc).clone(), expert);
                // An empty `workspace/symbol` query lists every definition (Expert's
                // default minimum is 2 characters): the Application view's macro-generated
                // entries (ADR 0423).
                cfg.settings = Some(serde_json::json!({
                    "workspaceSymbols": { "minQueryLength": 0 }
                }));
                // Called on the session thread after every delivery; never blocks.
                cfg.waker = Some(Arc::new(move || {
                    let _ = waker_tx.try_send(());
                }));
                let _ = ex_tx
                    .send(Session::start(&sup, cfg).map_err(|e| NotStarted::Failed(e.to_string())));
            });
        if let Err(e) = spawned {
            log::warn!("could not start the toolchain thread: {e}");
        }
        Pipeline {
            toolchain,
            formatter,
            expert,
            model,
            wake,
            wake_tx,
        }
    }
}

/// Events for the workspace.
pub enum ServicesEvent {
    /// The project's toolchain was resolved, statically (untrusted) or by running it.
    Toolchain(status::Toolchain),
    /// A transient message for the status bar.
    Notice(SharedString),
    /// The application model changed (provisional, probed or file mode), or a probe started
    /// or ended (`probing`).
    Model {
        /// The current model.
        model: Arc<ProjectModel>,
        /// A probe is running (the view shows "Reading project with Mix…" after 150 ms).
        probing: bool,
    },
    /// Expert is not installed and may only be downloaded with the user's consent: ask,
    /// then call [`ProjectServices::grant_download_consent`].
    ExpertConsent {
        /// The pinned version.
        version: SharedString,
        /// What would be downloaded.
        url: SharedString,
    },
    /// Expert's state changed (status bar; C-04).
    Expert(ExpertState),
    /// A session was installed or removed: open documents (re)open in it.
    Session,
    /// Diagnostics for one file.
    Diagnostics(FileDiagnostics),
    /// Expert answered for the first time, or finished a build or indexing pass: its
    /// `workspace/symbol` store may have changed (C-03, ADR 0423).
    ExpertBuilt,
    /// Whether tests can run changed (D-02): trust, the toolchain, the ExUnit formatter.
    /// Read [`ProjectServices::test_context`] for the current state.
    Runnable,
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
    /// The language client; holds the session (shared with the editors).
    client: lsp::Shared,
    /// Expert's registration with the job queue (it yields while user builds run).
    session_bg: Option<BackgroundId>,
    events: Option<Receiver<Event>>,
    probe_doc: Option<ProbeDoc>,
    probe: Option<Pending<Vec<Location>>>,
    next_probe: Option<Instant>,
    expert_status: SharedString,
    formatter_status: SharedString,
    /// The ExUnit formatter is prepared (test runs can start), or why not.
    formatter_ready: Result<(), SharedString>,
    /// The formatter is being prepared for a usable toolchain: runs asked for now can wait
    /// for it (ADR 1002).
    formatter_preparing: bool,
    semantic: bool,
    tasks: Vec<Task<()>>,
    poll: Option<Task<()>>,
    /// Wakes the drain (timers for probe retries and restart countdowns).
    wake_tx: Option<async_channel::Sender<()>>,
    /// Expert's work in progress, by token: (title, percent).
    progress: HashMap<String, (SharedString, Option<u32>)>,
    /// When Expert reported a crash, and the restart delay.
    crashed_at: Option<(Instant, SharedString, Duration)>,
    /// Why Expert's watchdog says it looks stuck, while it does (ADR 1082).
    stuck: Option<SharedString>,
    /// Expert's engine failed (its log line) for the running process (ADR 1232).
    no_engine: Option<SharedString>,
    /// The model from files (re-read before each re-probe; the file-mode fallback).
    provisional: Option<Arc<ProjectModel>>,
    /// The model shown: provisional, probed or file mode.
    model: Option<Arc<ProjectModel>>,
    probing: bool,
    reprobe: Debouncer,
    /// A toolchain declaration changed: resolve again before the next probe.
    reresolve: bool,
    reprobe_timer: Option<Task<()>>,
    reprobe_run: Option<Task<()>>,
}

impl EventEmitter<ServicesEvent> for ProjectServices {}

impl ProjectServices {
    /// Services that do nothing until [`open`](Self::open) is called.
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Stop Expert before the process exits (perf runs quit right after their last
        // marker; Session's own drop would not run at exit).
        cx.on_app_quit(|this: &mut Self, _| {
            let old = this.client.borrow_mut().set_session(None);
            if let Some(mut s) = old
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
            client: lsp::Client::new(),
            session_bg: None,
            events: None,
            probe_doc: None,
            probe: None,
            next_probe: None,
            expert_status: SharedString::new_static("not started (project not trusted)"),
            formatter_status: SharedString::new_static("—"),
            formatter_ready: Err(SharedString::new_static(
                "Waiting for the project's toolchain",
            )),
            formatter_preparing: false,
            semantic: false,
            tasks: Vec::new(),
            poll: None,
            wake_tx: None,
            progress: HashMap::new(),
            crashed_at: None,
            stuck: None,
            no_engine: None,
            provisional: None,
            model: None,
            probing: false,
            reprobe: Debouncer::default(),
            reresolve: false,
            reprobe_timer: None,
            reprobe_run: None,
        }
    }

    /// Lets a missing Expert be downloaded without asking (the perf switch only: the harness
    /// has no one to answer the consent prompt).
    pub fn set_download_consent(&mut self, consent: DownloadConsent) {
        self.download_consent = consent;
    }

    /// The user agreed to download Expert (after [`ServicesEvent::ExpertConsent`]).
    pub fn grant_download_consent(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.client.borrow().session() {
            self.expert_status = "downloading Expert".into();
            s.grant_download_consent();
        }
        self.set_expert(ExpertState::Downloading(None), cx);
    }

    /// The language client (shared with the editors).
    pub fn client(&self) -> lsp::Shared {
        self.client.clone()
    }

    /// If an executable of the project's toolchain is gone (an upgrade removed it), resolves
    /// the toolchain again now; a different one restarts the services (EXP-06, ADR 1084).
    /// Three `stat`s: called on a crash and on Restart Expert only.
    fn reresolve_if_gone(&mut self, cx: &mut Context<Self>) -> bool {
        let gone = self
            .toolchain
            .as_ref()
            .is_some_and(|t| t.executables_gone());
        if gone {
            log::info!("an executable of the project's toolchain is gone: resolving again");
            self.reresolve = true;
            self.reprobe_now(cx);
        }
        gone
    }

    /// Restarts Expert (status bar, command palette): a fresh server, restart count reset.
    /// If the toolchain it ran on is gone, the toolchain is resolved again first.
    pub fn restart_expert(&mut self, cx: &mut Context<Self>) -> bool {
        if self.reresolve_if_gone(cx) {
            return true;
        }
        let restarted = self
            .client
            .borrow()
            .session()
            .map(Session::restart)
            .is_some();
        if !restarted {
            return false;
        }
        self.semantic = false;
        self.crashed_at = None;
        self.stuck = None;
        self.no_engine = None;
        self.progress.clear();
        self.set_expert(ExpertState::Starting, cx);
        true
    }

    fn set_expert(&mut self, s: ExpertState, cx: &mut Context<Self>) {
        if self.client.borrow_mut().set_state(s.clone()) {
            cx.emit(ServicesEvent::Expert(s));
        }
    }

    /// Takes the session out of the client and stops it off the UI thread.
    fn drop_session(&mut self, why: &'static str, cx: &mut Context<Self>) {
        let old = self.client.borrow_mut().set_session(None);
        self.progress.clear();
        self.crashed_at = None;
        self.stuck = None;
        self.no_engine = None;
        if let Some(mut session) = old {
            cx.background_executor()
                .spawn(async move {
                    if !session.stop_and_wait(Duration::from_secs(5)) {
                        log::warn!("Expert did not stop within 5 s ({why})");
                    }
                })
                .detach();
            cx.emit(ServicesEvent::Session);
        }
    }

    /// The project's trust was revoked (`rev`; its tokens are already dead, so nothing new
    /// can start): stops the owned processes the services hold (Expert), off the UI thread,
    /// and falls back to the untrusted state. Returns how many running processes the
    /// revocation covers (`Revocation::to_stop` over the audit log).
    pub fn revoke(&mut self, rev: &Revocation, cx: &mut Context<Self>) -> usize {
        // The queue first (C-05 step 7): it stops its running jobs and drops queued ones.
        let by_queue = job_queue().revoke(rev);
        let to_stop = rev.to_stop(&supervisor().audit());
        log::info!(
            "trust for {} revoked: stopping {} owned process(es) {:?} ({} by the job queue)",
            rev.root.display(),
            to_stop.len(),
            to_stop,
            by_queue.len()
        );
        self.drop_session_bg();
        self.tasks.clear();
        self.poll = None;
        self.events = None;
        self.probe = None;
        self.reset_model_state();
        self.token = None;
        self.toolchain = None;
        self.semantic = false;
        // Expert (and anything it started) is stopped through the session's handle;
        // ide-lsp spawned it through the (now dead) token, so it is never restarted.
        self.drop_session("after revocation", cx);
        self.set_expert(ExpertState::Off("trust revoked".into()), cx);
        self.expert_status = "stopped (trust revoked)".into();
        self.formatter_status = "—".into();
        self.formatter_ready = Err("Waiting for the project's toolchain".into());
        self.formatter_preparing = false;
        cx.emit(ServicesEvent::Runnable);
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

    /// The open project's valid trust token, if it is trusted (terminals record their
    /// shells under it; C-06, ADR 0415).
    pub fn trust_token(&self) -> Option<TrustedProject> {
        self.token.clone().filter(TrustedProject::is_valid)
    }

    /// The trusted resolution of the project's toolchain, usable or not (`None` while
    /// resolving, and in an untrusted folder).
    pub fn trusted_toolchain(&self) -> Option<Arc<Toolchain>> {
        if self.trusted() {
            self.toolchain.clone()
        } else {
            None
        }
    }

    /// The trust token and the resolved, usable toolchain, for Mix jobs (C-05 step 3);
    /// otherwise why there are none (shown on the disabled command).
    pub fn mix_context(&self) -> Result<(TrustedProject, Arc<Toolchain>), SharedString> {
        let Some(token) = self.token.clone().filter(TrustedProject::is_valid) else {
            return Err(crate::exunit_ui::UNTRUSTED.into());
        };
        match &self.toolchain {
            None => Err("Waiting for the project's toolchain".into()),
            Some(tc) if !tc.is_usable() => {
                Err(format!("The toolchain is not usable: {}", tc.summary()).into())
            }
            Some(tc) => Ok((token, tc.clone())),
        }
    }

    /// The test-run context: [`mix_context`](Self::mix_context) once the IDE's ExUnit
    /// formatter is prepared (`ttw.s4`), or why runs cannot start.
    pub fn test_context(&self) -> Result<(TrustedProject, Arc<Toolchain>), SharedString> {
        let ctx = self.mix_context()?;
        match &self.formatter_ready {
            Ok(()) => Ok(ctx),
            Err(why) => Err(why.clone()),
        }
    }

    /// Whether test runs cannot start yet but will by themselves (ADR 1002): the folder is
    /// trusted and its toolchain is being resolved, or the IDE's ExUnit formatter is being
    /// prepared for a usable one. A run asked for now waits for it instead of being refused.
    pub fn tests_coming(&self) -> bool {
        self.trusted()
            && self.root.is_some()
            && self.formatter_ready.is_err()
            && (self.toolchain.is_none() || self.formatter_preparing)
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
        v.push(("Project model".into(), self.model_summary()));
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

    /// The open project's resolved toolchain: the trusted resolution, else the static one
    /// (untrusted); `None` while resolving. For the toolchain doctor (C-14).
    pub fn current_toolchain(&self) -> Option<Arc<Toolchain>> {
        self.toolchain.clone().or_else(|| self.static_tc.clone())
    }

    /// The open project's root.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Starts the open project's services again, from a fresh toolchain resolution (after
    /// the toolchain doctor installed one; C-14).
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.root.clone() {
            let token = self.token.clone().filter(TrustedProject::is_valid);
            self.open(root, token, None, cx);
        }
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
        self.drop_session_bg();
        self.drop_session("project closed", cx);
        self.events = None;
        self.probe = None;
        self.probe_doc = None;
        self.semantic = false;
        self.poll = None;
        self.tasks.clear();
        self.reset_model_state();
        self.formatter_ready = Err("Waiting for the project's toolchain".into());
        self.formatter_preparing = false;
        cx.emit(ServicesEvent::Runnable);
        let Some(token) = self.token.clone() else {
            self.set_expert(ExpertState::Off("folder not trusted".into()), cx);
            self.expert_status = "not started (folder not trusted)".into();
            self.formatter_status = "—".into();
            let task = self.detect_provisional(root.clone(), None, cx);
            self.tasks.push(task);
            let task = cx.spawn(async move |this, cx| {
                let tc = cx
                    .background_executor()
                    .spawn(
                        async move { static_toolchain(&supervisor(), &root, HostEnv::current()) },
                    )
                    .await;
                this.update(cx, |this, cx| {
                    log::info!("project toolchain (static, untrusted): {}", tc.summary());
                    let status = static_status(&tc);
                    this.static_tc = Some(Arc::new(tc));
                    cx.emit(ServicesEvent::Toolchain(status));
                })
                .ok();
            });
            self.tasks.push(task);
            return;
        };
        self.expert_status = "waiting for the toolchain".into();
        self.formatter_status = "waiting for the toolchain".into();
        self.set_expert(ExpertState::Waiting, cx);
        let consent = self.download_consent;
        let Pipeline {
            toolchain,
            formatter,
            expert,
            model,
            wake,
            wake_tx,
        } = prefetched.unwrap_or_else(|| Pipeline::start(token, consent));
        self.probing = root.join("mix.exs").is_file();
        let task = self.detect_provisional(root.clone(), Some(model), cx);
        self.tasks.push(task);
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
                this.update(cx, |this, cx| this.expert_started(r, wake, wake_tx, cx))
                    .ok();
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
        self.toolchain = Some(tc.clone());
        cx.emit(ServicesEvent::Toolchain(status::Toolchain::Done(
            ElixirProbe::from_toolchain(&tc),
        )));
        self.formatter_ready = Err("Preparing the IDE's ExUnit formatter".into());
        self.formatter_preparing = tc.is_usable();
        cx.emit(ServicesEvent::Runnable);
        if !tc.is_usable() {
            let why = tc.summary();
            log::warn!("toolchain not usable: {why}; no Expert, no test runs");
            self.expert_status = format!("not started: {why}").into();
            self.formatter_status = format!("not prepared: {why}").into();
            self.set_expert(
                ExpertState::Off(format!("toolchain not usable: {why}").into()),
                cx,
            );
        }
    }

    /// `ttw.s4`: a `mix test` can start once the toolchain is resolved and the IDE's ExUnit
    /// formatter is compiled for it (ADR 0092).
    fn formatter_prepared(&mut self, r: Result<Prepared, String>, cx: &mut Context<Self>) {
        self.formatter_preparing = false;
        match r {
            Ok(p) => {
                let what = if p.compiled { "compiled" } else { "cached" };
                let ms = p.elapsed.as_secs_f64() * 1000.0;
                log::info!("ExUnit formatter {what} in {ms:.0} ms");
                self.formatter_status = format!("{what} in {ms:.0} ms").into();
                self.formatter_ready = Ok(());
                cx.emit(ServicesEvent::Runnable);
                perf::reached(Phase::FirstRunnable, cx);
            }
            Err(e) => {
                log::warn!("ExUnit formatter: {e}");
                self.formatter_status = format!("failed: {e}").into();
                self.formatter_ready =
                    Err(format!("The IDE's ExUnit formatter could not be prepared: {e}").into());
                cx.emit(ServicesEvent::Runnable);
                cx.emit(ServicesEvent::Notice(
                    format!("Test runs unavailable: {e}").into(),
                ));
            }
        }
    }

    fn expert_started(
        &mut self,
        r: Result<(Session, Receiver<Event>), NotStarted>,
        wake: async_channel::Receiver<()>,
        wake_tx: async_channel::Sender<()>,
        cx: &mut Context<Self>,
    ) {
        match r {
            Ok((session, events)) => {
                self.drop_session_bg();
                self.session_bg =
                    Some(job_queue().add_background(Arc::new(session.priority_handle())));
                let old = self.client.borrow_mut().set_session(Some(session));
                debug_assert!(old.is_none());
                if let Some(doc) = &self.probe_doc {
                    self.client
                        .borrow_mut()
                        .open(&doc.path, 1, doc.text.clone());
                }
                self.events = Some(events);
                self.wake_tx = Some(wake_tx);
                self.expert_status = "starting".into();
                self.set_expert(ExpertState::Starting, cx);
                cx.emit(ServicesEvent::Session);
                self.start_polling(wake, cx);
            }
            Err(NotStarted::Failed(e)) => {
                log::warn!("Expert not started: {e}");
                self.expert_status = format!("not started: {e}").into();
                self.set_expert(ExpertState::Failed(e.into()), cx);
            }
            Err(NotStarted::MixProjectsBelow(n)) => {
                log::info!("Expert not started: no mix.exs here, {n} Mix project(s) below");
                self.expert_status = "not started: the folder is not a Mix project".into();
                let why = if n == 1 {
                    "this folder is not a Mix project; open the one inside it (Project view)"
                } else {
                    "this folder is not a Mix project; open one of those inside it (Project view)"
                };
                self.set_expert(ExpertState::Off(why.into()), cx);
            }
        }
    }

    fn drop_session_bg(&mut self) {
        if let Some(id) = self.session_bg.take() {
            job_queue().remove_background(id);
        }
    }

    fn reset_model_state(&mut self) {
        self.provisional = None;
        self.model = None;
        self.probing = false;
        self.reprobe = Debouncer::default();
        self.reresolve = false;
        self.reprobe_timer = None;
        self.reprobe_run = None;
    }

    /// The provisional model of `root` from files (off the UI thread), shown at once; then,
    /// for a trusted project, the probe's answer from `probed` (the pipeline's channel).
    fn detect_provisional(
        &mut self,
        root: PathBuf,
        probed: Option<Receiver<Result<ProjectModel, ProbeError>>>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let model = cx
                .background_executor()
                .spawn(async move { files::detect(&root) })
                .await;
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let ok = this
                .update(cx, |this, cx| {
                    log::info!(
                        "provisional application model: {} app(s) in {ms:.1} ms ({})",
                        model.apps.len(),
                        origin_text(&model)
                    );
                    let model = Arc::new(model);
                    this.provisional = Some(model.clone());
                    this.model = Some(model);
                    this.emit_model(cx);
                })
                .is_ok();
            let Some(probed) = probed.filter(|_| ok) else {
                return;
            };
            let r = cx
                .background_executor()
                .spawn(async move { probed.recv().ok() })
                .await;
            this.update(cx, |this, cx| match r {
                Some(r) => this.probe_finished(r, cx),
                None => {
                    // No mix.exs: nothing to probe; the provisional (file-mode) model stays.
                    this.probing = false;
                    this.emit_model(cx);
                }
            })
            .ok();
        })
    }

    fn emit_model(&mut self, cx: &mut Context<Self>) {
        if let Some(model) = &self.model {
            cx.emit(ServicesEvent::Model {
                model: model.clone(),
                probing: self.probing,
            });
        }
    }

    /// A probe ended: the probed model, or file mode over the provisional apps.
    fn probe_finished(&mut self, r: Result<ProjectModel, ProbeError>, cx: &mut Context<Self>) {
        self.probing = false;
        if !self.trusted() {
            // Revoked while it ran: the provisional model stays.
            return;
        }
        let model = match r {
            Ok(m) => m,
            Err(e) => match &self.provisional {
                Some(p) => (**p).clone().into_file_mode(e),
                None => return,
            },
        };
        self.model = Some(Arc::new(model));
        self.emit_model(cx);
    }

    /// A file changed (saved in the editor, or reported by the watcher): re-probe after the
    /// quiet period if it is one of ADR 0134's triggers. Untrusted projects never probe.
    pub fn file_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.trusted() {
            return;
        }
        let Some(model) = &self.model else { return };
        let Some(trigger) = reprobe::trigger(model, path) else {
            return;
        };
        log::info!("re-probe trigger: {trigger:?}");
        if matches!(trigger, Trigger::Toolchain(_)) {
            self.reresolve = true;
        }
        self.reprobe.note(Instant::now());
        self.schedule_reprobe(cx);
    }

    /// "Retry" (probe failed) and Refresh Project: probe again now.
    pub fn reprobe_now(&mut self, cx: &mut Context<Self>) {
        if !self.trusted()
            || self
                .root
                .as_ref()
                .is_none_or(|r| !r.join("mix.exs").is_file())
        {
            return;
        }
        let now = Instant::now();
        self.reprobe
            .note(now.checked_sub(reprobe::DEFAULT_QUIET).unwrap_or(now));
        self.schedule_reprobe(cx);
    }

    fn schedule_reprobe(&mut self, cx: &mut Context<Self>) {
        if self.reprobe_timer.is_some() {
            return;
        }
        self.reprobe_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some(deadline)) = this.update(cx, |this, _| this.reprobe.deadline()) else {
                    break;
                };
                let wait = deadline.saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let started = this
                    .update(cx, |this, cx| {
                        if this.reprobe.poll(Instant::now()) {
                            this.start_reprobe(cx);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(true);
                if started {
                    break;
                }
            }
            this.update(cx, |this, _| this.reprobe_timer = None).ok();
        }));
    }

    /// Runs one re-probe off the UI thread: re-read the provisional model (the file-mode
    /// fallback), resolve the toolchain again if its declaration changed, then probe.
    fn start_reprobe(&mut self, cx: &mut Context<Self>) {
        let (Some(token), Some(root)) = (self.token.clone(), self.root.clone()) else {
            self.reprobe.finished();
            return;
        };
        let reresolve = std::mem::take(&mut self.reresolve);
        let tc = self.toolchain.clone();
        self.probing = true;
        self.emit_model(cx);
        self.reprobe_run = Some(cx.spawn(async move |this, cx| {
            let (provisional, tc, r, reresolve) = cx
                .background_executor()
                .spawn(async move {
                    let sup = supervisor();
                    let provisional = files::detect(&root);
                    // An upgrade that removed the resolved install counts as a change of
                    // declaration (EXP-06, ADR 1084).
                    let reresolve =
                        reresolve || tc.as_ref().is_some_and(|tc| tc.executables_gone());
                    let tc = match tc {
                        Some(tc) if !reresolve => tc,
                        _ => Arc::new(resolve_toolchain(&sup, &Request::trusted(&token))),
                    };
                    let r = if root.join("mix.exs").is_file() {
                        run_probe(&sup, &token, &tc)
                    } else {
                        Err(ProbeError::Project {
                            kind: "no_project".into(),
                            message: "mix.exs is gone".into(),
                            detail: String::new(),
                        })
                    };
                    (provisional, tc, r, reresolve)
                })
                .await;
            this.update(cx, |this, cx| {
                if reresolve && this.trusted() {
                    match this.toolchain.clone() {
                        None => this.toolchain_resolved(tc, cx),
                        Some(old) if old.runs_same_as(&tc) => log::info!(
                            "project toolchain resolved again, unchanged: {}",
                            tc.summary()
                        ),
                        Some(old) => {
                            // Expert and the ExUnit formatter run on the old toolchain: start
                            // the project's services again on the new one (EXP-06, ADR 1084).
                            log::info!(
                                "project toolchain changed ({} -> {}): restarting its services",
                                old.summary(),
                                tc.summary()
                            );
                            cx.emit(ServicesEvent::Notice(
                                "The project's toolchain changed: restarting Expert".into(),
                            ));
                            this.reprobe.finished();
                            this.reprobe_run = None;
                            this.probing = false;
                            this.reopen(cx);
                            return;
                        }
                    }
                }
                let no_project = matches!(
                    provisional.origin,
                    Origin::FileMode(FileModeReason::NoMixProject { .. })
                );
                this.provisional = Some(Arc::new(provisional));
                this.reprobe.finished();
                this.reprobe_run = None;
                if no_project {
                    // mix.exs removed: show the folder as files (with its candidates).
                    this.probing = false;
                    this.model = this.provisional.clone();
                    this.emit_model(cx);
                } else {
                    this.probe_finished(r, cx);
                }
                if this.reprobe.deadline().is_some() {
                    this.schedule_reprobe(cx);
                }
            })
            .ok();
        }));
    }

    /// One line for About: where the model came from and how long the probe took.
    fn model_summary(&self) -> SharedString {
        let Some(m) = &self.model else {
            return SharedString::new_static("—");
        };
        let mut s = format!("{}, {} app(s)", origin_text(m), m.apps.len());
        if let Some(f) = &m.probe {
            s.push_str(&format!(
                ", probe {:.0} ms (eval {:.0} ms, module {})",
                f.elapsed.as_secs_f64() * 1000.0,
                f.eval.as_secs_f64() * 1000.0,
                if f.beam_cached { "cached" } else { "compiled" }
            ));
        }
        if self.probing {
            s.push_str(", probing");
        }
        s.into()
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
        {
            let mut c = self.client.borrow_mut();
            if c.version(path).is_none() {
                c.open(path, 1, text.to_owned());
            }
        }
        self.probe_doc = Some(ProbeDoc {
            path: path.to_owned(),
            text: text.to_owned(),
            pos,
        });
    }

    /// Drains the session whenever its waker (or one of our timers) fires.
    fn start_polling(&mut self, wake: async_channel::Receiver<()>, cx: &mut Context<Self>) {
        self.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(more) = this.update(cx, |this, cx| this.poll(cx)) else {
                    break;
                };
                if !more || wake.recv().await.is_err() {
                    break;
                }
            }
        }));
    }

    /// Wakes the drain after `d` (probe retries, the crash countdown).
    fn wake_after(&self, d: Duration, cx: &mut Context<Self>) {
        let Some(tx) = self.wake_tx.clone() else {
            return;
        };
        cx.background_executor()
            .spawn({
                let timer = cx.background_executor().timer(d);
                async move {
                    timer.await;
                    let _ = tx.try_send(());
                }
            })
            .detach();
    }

    /// Drains session events, delivers request results and drives the definition probe.
    /// Returns false to stop draining.
    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(events) = self.events.take() else {
            return false;
        };
        let mut ready = false;
        let mut stopped = false;
        while let Ok(ev) = events.try_recv() {
            match ev {
                Event::Status(Status::Ready(caps)) => {
                    log::info!(
                        "Expert ready: {} {}",
                        caps.server_name.as_deref().unwrap_or("?"),
                        caps.server_version.as_deref().unwrap_or("")
                    );
                    self.expert_status = "initialized; building the project".into();
                    self.client.borrow_mut().set_caps(caps);
                    self.crashed_at = None;
                    ready = true;
                }
                Event::Status(Status::Failed(ref f))
                    if let Failure::Provision(ProvisionError::ConsentRequired { version, url }) =
                        &**f =>
                {
                    log::info!("Expert {version} is not installed; asking to download {url}");
                    self.expert_status = "not installed (download not allowed yet)".into();
                    self.set_expert(ExpertState::NeedsConsent, cx);
                    cx.emit(ServicesEvent::ExpertConsent {
                        version: SharedString::new_static(version),
                        url: url.clone().into(),
                    });
                }
                Event::Status(Status::Failed(f)) => {
                    log::warn!("Expert failed: {f}");
                    self.expert_status = format!("failed: {f}").into();
                    self.crashed_at = None;
                    self.set_expert(ExpertState::Failed(f.to_string().into()), cx);
                    cx.emit(ServicesEvent::Notice(format!("Expert failed: {f}").into()));
                }
                Event::Status(Status::Crashed {
                    reason,
                    stderr_tail,
                    restart_in,
                }) => {
                    log::warn!("Expert crashed: {reason}");
                    self.expert_status = format!("crashed: {reason}").into();
                    self.progress.clear();
                    self.semantic = false;
                    let reason = SharedString::from(reason);
                    self.client
                        .borrow_mut()
                        .set_last_crash(reason.clone(), stderr_tail.into());
                    self.crashed_at = restart_in.map(|d| (Instant::now(), reason.clone(), d));
                    self.set_expert(ExpertState::Crashed { reason, restart_in }, cx);
                    if restart_in.is_some() {
                        self.wake_after(Duration::from_secs(1), cx);
                    }
                    self.reresolve_if_gone(cx);
                }
                Event::Status(Status::Provisioning) => {
                    self.set_expert(ExpertState::Downloading(None), cx);
                }
                Event::Status(Status::Starting { attempt }) => {
                    log::debug!("Expert: starting (attempt {attempt})");
                    self.crashed_at = None;
                    self.stuck = None;
                    self.no_engine = None;
                    self.set_expert(ExpertState::Starting, cx);
                }
                Event::Status(Status::Stopped) => {
                    stopped = true;
                    self.set_expert(ExpertState::Off("stopped".into()), cx);
                }
                Event::Download { received, total } => {
                    let pct = total
                        .filter(|t| *t > 0)
                        .map(|t| (received.saturating_mul(100) / t).min(100) as u8);
                    self.set_expert(ExpertState::Downloading(pct), cx);
                }
                Event::SemanticReady { since_spawn } => {
                    self.semantic = true;
                    let ms = since_spawn.as_secs_f64() * 1000.0;
                    log::info!("ttw.s3: Expert answered definition {ms:.0} ms after spawn");
                    self.expert_status =
                        format!("answers definitions ({ms:.0} ms after spawn)").into();
                    perf::check_exit(Phase::ExpertReady, cx);
                    cx.emit(ServicesEvent::ExpertBuilt);
                }
                Event::Progress(p) => {
                    log::debug!("Expert progress: {p:?}");
                    if p.done {
                        if self.progress.remove(&p.token).is_some()
                            && self.progress.is_empty()
                            && self.semantic
                        {
                            cx.emit(ServicesEvent::ExpertBuilt);
                        }
                    } else {
                        self.progress
                            .insert(p.token, (p.title.into(), p.percentage));
                    }
                    if self.client.borrow().session().is_some() && self.ready_state() {
                        let s = self.busy_state();
                        self.set_expert(s, cx);
                    }
                }
                Event::Stuck { reason } => {
                    log::warn!("Expert looks stuck: {reason}");
                    self.expert_status = format!("looks stuck: {reason}").into();
                    self.stuck = Some(reason.into());
                    if self.ready_state() {
                        let s = self.busy_state();
                        self.set_expert(s, cx);
                    }
                    cx.emit(ServicesEvent::Notice(
                        "Expert looks stuck. Click its status item to restart it.".into(),
                    ));
                }
                Event::Unstuck => {
                    log::info!("Expert is moving again");
                    self.stuck = None;
                    if self.ready_state() {
                        let s = self.busy_state();
                        self.set_expert(s, cx);
                    }
                }
                Event::EngineWaiting => {
                    log::info!("Expert: waiting for another window's engine start");
                    self.expert_status = "waiting for another Expert's engine start".into();
                    self.set_expert(ExpertState::WaitingForEngine, cx);
                }
                Event::EngineFailed { reason } => {
                    log::warn!("Expert's engine failed: {reason}");
                    self.expert_status = format!("engine failed: {reason}").into();
                    self.no_engine = Some(reason.into());
                    let s = self.busy_state();
                    self.set_expert(s, cx);
                    cx.emit(ServicesEvent::Notice(
                        "Expert's engine did not start. Click its status item to restart it."
                            .into(),
                    ));
                }
                Event::EngineRecovered => {
                    // Expert started its engine again by itself (ADR 1261): requests go
                    // again, and the status shows its work or "ready".
                    log::info!("Expert's engine started again");
                    self.expert_status = "engine started again".into();
                    self.no_engine = None;
                    let s = self.busy_state();
                    self.set_expert(s, cx);
                }
                Event::Diagnostics(d) => cx.emit(ServicesEvent::Diagnostics(d)),
                Event::Message { level, text } => {
                    log::info!("Expert: {text}");
                    if level <= MessageLevel::Warning {
                        cx.emit(ServicesEvent::Notice(format!("Expert: {text}").into()));
                    }
                }
                Event::Log { level, text } => {
                    if level <= MessageLevel::Warning {
                        log::debug!("Expert log: {text}");
                    }
                }
            }
        }
        self.events = Some(events);
        if ready {
            let s = self.busy_state();
            self.set_expert(s, cx);
            if self.next_probe.is_none() {
                self.next_probe = Some(Instant::now());
            }
        }
        // The crash countdown in the status bar.
        if let Some((at, reason, d)) = self.crashed_at.clone() {
            let left = d.saturating_sub(at.elapsed());
            if !left.is_zero() {
                self.set_expert(
                    ExpertState::Crashed {
                        reason,
                        restart_in: Some(left),
                    },
                    cx,
                );
                self.wake_after(left.min(Duration::from_secs(1)), cx);
            }
        }
        self.client.borrow_mut().poll_waiters();
        if !self.semantic {
            self.drive_probe(cx);
        }
        !stopped
    }

    /// Whether the state is ready-ish (ready or busy), so progress may change it.
    fn ready_state(&self) -> bool {
        self.client.borrow().state().accepts_requests()
    }

    /// Ready, or busy with the most recent work in progress.
    fn busy_state(&self) -> ExpertState {
        busy_state(
            self.no_engine.as_ref(),
            self.stuck.as_ref(),
            self.progress.values().next(),
        )
    }

    fn drive_probe(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = &self.probe_doc else { return };
        if let Some(p) = &mut self.probe {
            let Some(r) = p.try_take() else { return };
            self.probe = None;
            let retry = match r {
                Ok(v) if !v.is_empty() => return, // SemanticReady follows
                Ok(_) | Err(LspError::NotReady | LspError::ServerCrashed | LspError::Timeout) => {
                    PROBE_RETRY
                }
                Err(LspError::Stale) => Duration::ZERO, // edited: ask at the new version
                Err(e) => {
                    log::debug!("definition probe: {e}");
                    Duration::from_secs(1)
                }
            };
            self.next_probe = Some(Instant::now() + retry);
            self.wake_after(retry, cx);
            return;
        }
        if self.next_probe.is_some_and(|t| Instant::now() >= t) {
            let c = self.client.borrow();
            let (Some(session), Some(version)) = (c.session(), c.version(&doc.path)) else {
                return;
            };
            self.probe = Some(session.definition(&doc.path, version, doc.pos));
        }
    }
}

/// How a model's origin is described in logs and About.
pub fn origin_text(m: &ProjectModel) -> &'static str {
    match &m.origin {
        Origin::Provisional => "provisional (from files)",
        Origin::Probed => "probed (Mix)",
        Origin::FileMode(FileModeReason::NoMixProject { .. }) => "file mode (no mix.exs)",
        Origin::FileMode(FileModeReason::ProbeFailed(_)) => "file mode (probe failed)",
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

/// The state of a running Expert: a failed engine first (it never says "ready" then; ADR
/// 1232), then the watchdog's verdict, then its work in progress.
fn busy_state(
    no_engine: Option<&SharedString>,
    stuck: Option<&SharedString>,
    progress: Option<&(SharedString, Option<u32>)>,
) -> ExpertState {
    if let Some(why) = no_engine {
        return ExpertState::NoEngine(why.clone());
    }
    if let Some(why) = stuck {
        return ExpertState::Stuck(why.clone());
    }
    match progress {
        Some((t, p)) => ExpertState::Busy(t.clone(), *p),
        None => ExpertState::Ready,
    }
}

#[cfg(test)]
mod expert_state_tests {
    use super::{ExpertState, busy_state};
    use gpui_kit::SharedString;

    #[test]
    fn a_failed_engine_never_shows_as_ready() {
        let why = SharedString::from("Failed to start project node for app");
        let work = (SharedString::from("Building app"), None);
        let s = busy_state(Some(&why), None, None);
        assert_eq!(s, ExpertState::NoEngine(why.clone()));
        assert_eq!(s.label().as_ref(), "Expert: engine failed. Restart?");
        assert!(!s.accepts_requests());
        // Over work in progress and the watchdog too.
        let stuck = SharedString::from("no progress");
        assert_eq!(
            busy_state(Some(&why), Some(&stuck), Some(&work)),
            ExpertState::NoEngine(why)
        );
        assert_eq!(busy_state(None, None, None), ExpertState::Ready);
        assert_eq!(
            busy_state(None, None, Some(&work)),
            ExpertState::Busy("Building app".into(), None)
        );
        assert_eq!(
            ExpertState::WaitingForEngine.label().as_ref(),
            "Expert: waiting for another window"
        );
    }
}
