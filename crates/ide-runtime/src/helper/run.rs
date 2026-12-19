//! Runtime runs (RT-01, ticket E-01; ADR 0291): one development VM started for a trusted
//! project, instrumented with the helper or plain, through ide-proc supervision and the
//! project's trust token, with one identity per run and defined stop and detach.
//!
//! - **Instrumented**: the helper is injected (ADR 0105) and attaches during boot;
//!   [`RuntimeRun::poll`] notices it without blocking. If it does not attach within
//!   [`RunOptions::attach_timeout`], or fails, the app keeps running and the run is
//!   [`Uninstrumented`] with the reason (the helper's own stderr line when the run dock
//!   passes output to [`RuntimeRun::note_output`]).
//! - **Plain**: no listener, no helper, no `IRIDIS_RUNTIME_*` variables.
//! - **Detach** removes the instrumentation only: the helper kills its workers, drops its
//!   node monitor and stamp cache and exits; the VM keeps running as the same owned run.
//! - **Stop** detaches (briefly), then stops the whole owned tree (graceful, then forced;
//!   `epmd` spared), and reports what remained (normally nothing).
//! - A VM that exits or crashes ends the run: pending requests fail with
//!   [`RuntimeError::TargetDown`], the run is [`RunState::Exited`] with the exit status.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use ide_mix::TrustedProject;
use ide_proc::{
    CommandSpec, ExitInfo, OwnedProcess, PtyProcess, PtySize, RunId, StopOptions, StopReport,
    Supervisor,
};

use super::launch::{HelperDist, RESTORE_VAR};
use super::protocol::{Distribution, ENV_PREFIX, NodeInfo, RuntimeError};
use super::session::{AttachError, LaunchError, RuntimeClient, RuntimeListener, RuntimeSession};
use crate::channel::CloseReason;

/// With or without the runtime helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    /// Inject the helper: the runtime workspace attaches.
    Instrumented,
    /// Start the command unchanged.
    Plain,
}

/// Pipes or a pseudo-terminal (IEx).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stdio {
    /// The spec's own stdio modes.
    Pipes,
    /// A pseudo-terminal of this size.
    Pty(PtySize),
}

/// Options for [`RuntimeRun::start`].
#[derive(Clone, Copy, Debug)]
pub struct RunOptions {
    /// Helper or not.
    pub mode: LaunchMode,
    /// Pipes or a PTY.
    pub stdio: Stdio,
    /// How long an instrumented run waits for the helper before it reports
    /// [`Uninstrumented::NotConnected`] (default 30 s: Mix may compile first).
    pub attach_timeout: Duration,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions {
            mode: LaunchMode::Instrumented,
            stdio: Stdio::Pipes,
            attach_timeout: Duration::from_secs(30),
        }
    }
}

/// Why a run has no runtime view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Uninstrumented {
    /// Started plain.
    Plain,
    /// The helper did not attach in time. `helper_said` is its stderr line, if seen.
    NotConnected {
        /// The `iridis_helper: …` line from the VM's output.
        helper_said: Option<String>,
    },
    /// The helper connected but the handshake or identity request failed.
    AttachFailed(String),
    /// The helper's connection ended while the VM kept running.
    HelperGone(String),
}

/// Lifecycle of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunState {
    /// Waiting for the helper to attach.
    Starting,
    /// The runtime view is available ([`RuntimeRun::session`]).
    Attached,
    /// Running without a runtime view.
    Uninstrumented(Uninstrumented),
    /// The user detached the runtime view; the VM keeps running.
    Detached,
    /// The VM exited (on its own or crashed).
    Exited(Option<ExitInfo>),
    /// The IDE stopped the run.
    Stopped {
        /// Owned processes still alive after the stop (0 unless something is stuck).
        remaining: usize,
    },
}

/// Connection state for the RT-01 header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    /// Waiting for the helper.
    Connecting,
    /// Attached.
    Connected,
    /// No runtime view (see [`RunState`]).
    NotConnected,
    /// The VM is not running.
    Ended,
}

/// The identity of a run: stable for its lifetime, distinct for every run (models and
/// cached answers are tagged with `session` and discarded when it changes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunIdentity {
    /// Random per run (the channel's session ID for instrumented runs; drawn from the OS
    /// CSPRNG for plain ones).
    pub session: u64,
    /// The ide-proc job.
    pub run_id: RunId,
    /// OS process ID of the root process (`mix`, `iex`, `elixir`: a script on some OSes;
    /// the VM's own OS PID is in [`RunStatus::os_pid`] once attached).
    pub root_pid: u32,
}

/// Everything the RT-01 header shows, as plain data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunStatus {
    /// Identity.
    pub identity: RunIdentity,
    /// State.
    pub state: RunState,
    /// Connection state.
    pub connection: Connection,
    /// `node()`, or `None` while unknown. With [`distribution_disabled`](Self::distribution_disabled)
    /// the header shows "distribution disabled".
    pub node: Option<String>,
    /// Unnamed VM.
    pub distribution_disabled: bool,
    /// OTP release.
    pub otp: Option<String>,
    /// ERTS version.
    pub erts: Option<String>,
    /// Elixir version.
    pub elixir: Option<String>,
    /// The VM's OS PID.
    pub os_pid: Option<String>,
    /// VM uptime now (from the VM's report at attach, advanced by the IDE's clock).
    pub uptime: Option<Duration>,
    /// When the VM started (wall clock, derived at attach).
    pub vm_started: Option<SystemTime>,
}

enum Vm {
    Pipe(OwnedProcess),
    Pty(PtyProcess),
}

impl Vm {
    fn process(&mut self) -> &mut OwnedProcess {
        match self {
            Vm::Pipe(p) => p,
            Vm::Pty(p) => p.process_mut(),
        }
    }

    fn process_ref(&self) -> &OwnedProcess {
        match self {
            Vm::Pipe(p) => p,
            Vm::Pty(p) => p.process(),
        }
    }

    fn stop(&mut self, opts: StopOptions) -> io::Result<StopReport> {
        match self {
            Vm::Pipe(p) => p.stop(opts),
            Vm::Pty(p) => p.stop(opts),
        }
    }
}

/// Longest helper diagnostic line kept.
const DIAG_MAX: usize = 512;
const DIAG_PREFIX: &[u8] = b"iridis_helper: ";

/// One development VM and its optional runtime view.
pub struct RuntimeRun {
    vm: Vm,
    listener: Option<RuntimeListener>,
    session: Option<RuntimeSession>,
    identity: RunIdentity,
    state: RunState,
    started: Instant,
    attach_timeout: Duration,
    attached_at: Option<Instant>,
    info: Option<NodeInfo>,
    diag: Option<String>,
    line: Vec<u8>,
}

impl std::fmt::Debug for RuntimeRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeRun")
            .field("identity", &self.identity)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// `spec` for a plain run: the IDE's own channel variables and the helper's restore
/// variable removed, so nothing instruments it by accident. Pure; spawns nothing.
pub fn plain_spec(spec: CommandSpec) -> CommandSpec {
    let mut port = String::from(ENV_PREFIX);
    port.push_str("_PORT");
    let mut token = String::from(ENV_PREFIX);
    token.push_str("_TOKEN");
    spec.env_remove(port)
        .env_remove(token)
        .env_remove(RESTORE_VAR)
}

fn random_session() -> u64 {
    let mut b = [0u8; 8];
    // The OS CSPRNG; a failure only weakens uniqueness, which the RunId still provides.
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b) | 1
}

impl RuntimeRun {
    /// Starts `spec` (an `iex -S mix`, `mix run --no-halt`, `mix phx.server`, `elixir` or
    /// `erl` command from the project's trusted toolchain) in `cwd` for the trusted
    /// `project`: nothing is spawned unless the token is valid and covers `cwd` (spec
    /// §9.2), and the run is recorded under the token so revoking trust stops it.
    pub fn start(
        sup: &Supervisor,
        project: &TrustedProject,
        cwd: &Path,
        spec: CommandSpec,
        dist: &HelperDist,
        opts: RunOptions,
    ) -> Result<RuntimeRun, LaunchError> {
        if !project.covers(cwd) {
            return Err(LaunchError::Untrusted);
        }
        // `-s iridis_helper start` with the module missing aborts the VM's boot, so a
        // damaged helper directory must never be injected: run plain and say why
        // (spec §8.8.1: the app runs; the UI says why the helper did not load).
        let missing = opts.mode == LaunchMode::Instrumented && !dist.is_complete();
        let mode = if missing {
            LaunchMode::Plain
        } else {
            opts.mode
        };
        let (listener, spec) = match mode {
            LaunchMode::Instrumented => {
                let l = RuntimeListener::bind().map_err(LaunchError::Io)?;
                let s = l
                    .instrument(spec.cwd(cwd), dist)
                    .map_err(LaunchError::Inject)?;
                (Some(l), s)
            }
            LaunchMode::Plain => (None, plain_spec(spec.cwd(cwd))),
        };
        let spawn_err = |e: io::Error| {
            if e.kind() == io::ErrorKind::PermissionDenied && !project.is_valid() {
                LaunchError::Untrusted
            } else {
                LaunchError::Io(e)
            }
        };
        let mut vm = match opts.stdio {
            Stdio::Pipes => Vm::Pipe(project.spawn(sup, &spec).map_err(spawn_err)?),
            Stdio::Pty(size) => Vm::Pty(project.spawn_pty(sup, &spec, size).map_err(spawn_err)?),
        };
        let session = match &listener {
            Some(l) => l.listener().session_id(),
            None => random_session(),
        };
        let p = vm.process();
        let identity = RunIdentity {
            session,
            run_id: p.run_id(),
            root_pid: p.pid(),
        };
        let state = match (mode, missing) {
            (LaunchMode::Instrumented, _) => RunState::Starting,
            (LaunchMode::Plain, true) => RunState::Uninstrumented(Uninstrumented::AttachFailed(
                String::from("the runtime helper's files are missing; started without it"),
            )),
            (LaunchMode::Plain, false) => RunState::Uninstrumented(Uninstrumented::Plain),
        };
        Ok(RuntimeRun {
            vm,
            listener,
            session: None,
            identity,
            state,
            started: Instant::now(),
            attach_timeout: opts.attach_timeout,
            attached_at: None,
            info: None,
            diag: None,
            line: Vec::new(),
        })
    }

    /// Identity.
    pub fn identity(&self) -> RunIdentity {
        self.identity
    }

    /// State.
    pub fn state(&self) -> &RunState {
        &self.state
    }

    /// The attached session (node events: call [`poll`](Self::poll)).
    pub fn session(&self) -> Option<&RuntimeSession> {
        self.session.as_ref()
    }

    /// The attached session, mutably (node list reconciliation).
    pub fn session_mut(&mut self) -> Option<&mut RuntimeSession> {
        self.session.as_mut()
    }

    /// A request handle, while attached.
    pub fn client(&self) -> Option<RuntimeClient> {
        self.session.as_ref().map(|s| s.client().clone())
    }

    /// The VM process (to read its output, or the PTY via [`pty_mut`](Self::pty_mut)).
    pub fn process_mut(&mut self) -> &mut OwnedProcess {
        self.vm.process()
    }

    /// The VM process, read-only (its live process tree; C-10 matches Mix's compile
    /// notifications to the run by OS pid).
    pub fn process(&self) -> &OwnedProcess {
        self.vm.process_ref()
    }

    /// The PTY, for [`Stdio::Pty`] runs.
    pub fn pty_mut(&mut self) -> Option<&mut PtyProcess> {
        match &mut self.vm {
            Vm::Pty(p) => Some(p),
            Vm::Pipe(_) => None,
        }
    }

    /// The helper's diagnostic line (`not connected, the application runs
    /// uninstrumented: …`), if the run dock passed it to [`note_output`](Self::note_output).
    pub fn helper_diagnostic(&self) -> Option<&str> {
        self.diag.as_deref()
    }

    /// Output from the VM (stdout or stderr, any chunking), so the run can show the
    /// helper's own reason when it fails. Keeps only the first `iridis_helper: ` line
    /// (bounded); never stores other output.
    pub fn note_output(&mut self, chunk: &[u8]) {
        if self.diag.is_some() {
            return;
        }
        for &b in chunk {
            if b == b'\n' || b == b'\r' {
                self.take_line();
            } else if self.line.len() < DIAG_MAX + DIAG_PREFIX.len() {
                self.line.push(b);
            }
        }
    }

    fn take_line(&mut self) {
        if let Some(at) = self
            .line
            .windows(DIAG_PREFIX.len())
            .position(|w| w == DIAG_PREFIX)
        {
            let text = &self.line[at + DIAG_PREFIX.len()..];
            let text = &text[..text.len().min(DIAG_MAX)];
            self.diag = Some(String::from_utf8_lossy(text).into_owned());
            if let RunState::Uninstrumented(Uninstrumented::NotConnected { helper_said }) =
                &mut self.state
            {
                *helper_said = self.diag.clone();
            }
        }
        self.line.clear();
    }

    /// Non-blocking progress: attaches the helper when it connects, times the attach out,
    /// applies node events, and notices the VM's exit. Returns whether the state changed.
    pub fn poll(&mut self) -> bool {
        let before = self.state.clone();
        if let Ok(Some(exit)) = self.vm.process().try_wait()
            && !matches!(self.state, RunState::Stopped { .. } | RunState::Exited(_))
        {
            self.end_session();
            self.state = RunState::Exited(Some(exit));
            return true;
        }
        match self.state {
            RunState::Starting => self.try_attach(),
            RunState::Attached => {
                if let Some(s) = &mut self.session {
                    s.poll_events();
                    if let Some(r) = s.ended().cloned() {
                        self.session = None;
                        // The VM may be on its way out; if not, the helper alone is gone.
                        let exited = self
                            .vm
                            .process()
                            .wait_timeout(Duration::from_millis(200))
                            .ok()
                            .flatten();
                        self.state = match exited {
                            Some(e) => RunState::Exited(Some(e)),
                            None => {
                                let mut m = String::new();
                                let _ = std::fmt::Write::write_fmt(
                                    &mut m,
                                    format_args!("helper connection ended ({r:?})"),
                                );
                                RunState::Uninstrumented(Uninstrumented::HelperGone(m))
                            }
                        };
                    }
                }
            }
            _ => {}
        }
        self.state != before
    }

    fn try_attach(&mut self) {
        let Some(l) = &self.listener else { return };
        match l.accept(Duration::ZERO) {
            Ok(s) => {
                self.info = Some(s.info().clone());
                self.attached_at = Some(Instant::now());
                self.session = Some(s);
                self.listener = None;
                self.state = RunState::Attached;
            }
            Err(AttachError::NotConnected) => {
                if self.started.elapsed() >= self.attach_timeout {
                    self.listener = None;
                    self.state = RunState::Uninstrumented(Uninstrumented::NotConnected {
                        helper_said: self.diag.clone(),
                    });
                }
            }
            Err(e) => {
                let mut m = String::new();
                let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{e}"));
                self.listener = None;
                self.state = RunState::Uninstrumented(Uninstrumented::AttachFailed(m));
            }
        }
    }

    /// Blocks (polling) until the run leaves [`RunState::Starting`] or `timeout` passes;
    /// for background threads and tests. Returns the state.
    pub fn wait_attached(&mut self, timeout: Duration) -> &RunState {
        let deadline = Instant::now() + timeout;
        while self.state == RunState::Starting && Instant::now() < deadline {
            if !self.poll() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        &self.state
    }

    fn end_session(&mut self) {
        self.listener = None;
        self.session = None;
    }

    /// Removes the instrumentation; the VM keeps running (still owned: stop it with
    /// [`stop`](Self::stop), or it stops when trust is revoked or the IDE exits). `None`
    /// when no session was attached (an attach in progress is abandoned).
    pub fn detach(&mut self, timeout: Duration) -> Result<Option<CloseReason>, RuntimeError> {
        self.listener = None;
        let running = !matches!(self.state, RunState::Exited(_) | RunState::Stopped { .. });
        let Some(s) = self.session.take() else {
            if running {
                self.state = RunState::Detached;
            }
            return Ok(None);
        };
        let r = s.detach(timeout);
        if running {
            self.state = RunState::Detached;
        }
        r.map(Some)
    }

    /// Stops the run: detaches if attached (at most `min(1 s, grace)`), then stops the
    /// whole owned tree with `opts`. The report's `remaining` is empty unless a process is
    /// stuck (then it is listed).
    pub fn stop(&mut self, opts: StopOptions) -> io::Result<StopReport> {
        if self.session.is_some() {
            let _ = self.detach(opts.grace.min(Duration::from_secs(1)));
        }
        self.end_session();
        let report = self.vm.stop(opts)?;
        self.state = RunState::Stopped {
            remaining: report.remaining.len(),
        };
        Ok(report)
    }

    /// The RT-01 header.
    pub fn status(&self) -> RunStatus {
        let connection = match self.state {
            RunState::Starting => Connection::Connecting,
            RunState::Attached => Connection::Connected,
            RunState::Uninstrumented(_) | RunState::Detached => Connection::NotConnected,
            RunState::Exited(_) | RunState::Stopped { .. } => Connection::Ended,
        };
        let running = connection != Connection::Ended;
        let info = self.info.as_ref();
        let uptime = match (info, self.attached_at) {
            (Some(i), Some(at)) if running => Some(i.uptime + at.elapsed()),
            _ => None,
        };
        let vm_started = match (info, self.attached_at) {
            (Some(i), Some(at)) => SystemTime::now()
                .checked_sub(at.elapsed())
                .and_then(|t| t.checked_sub(i.uptime)),
            _ => None,
        };
        // The node list's own entry is newer than the attach-time identity (distribution
        // can start or stop while the app runs).
        let own = self
            .session
            .as_ref()
            .map(|s| s.node_table().own())
            .filter(|o| !o.name.is_empty());
        RunStatus {
            identity: self.identity,
            state: self.state.clone(),
            connection,
            node: own
                .map(|o| o.name.clone())
                .or_else(|| info.map(|i| i.node.clone())),
            distribution_disabled: match own {
                Some(o) => !o.alive,
                None => info.is_some_and(|i| i.distribution == Distribution::Disabled),
            },
            otp: info.map(|i| i.otp_release.clone()),
            erts: info.map(|i| i.erts_vsn.clone()),
            elixir: info.and_then(|i| i.elixir_vsn.clone()),
            os_pid: info.map(|i| i.os_pid.clone()),
            uptime,
            vm_started,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn plain_spec_removes_instrumentation_variables() {
        let spec = CommandSpec::new("mix")
            .env("IRIDIS_RUNTIME_PORT", "1")
            .env("IRIDIS_RUNTIME_TOKEN", "x")
            .env("KEEP", "1");
        let s = plain_spec(spec);
        assert_eq!(s.get_env("IRIDIS_RUNTIME_PORT"), Some(None));
        assert_eq!(s.get_env("IRIDIS_RUNTIME_TOKEN"), Some(None));
        assert_eq!(s.get_env(RESTORE_VAR), Some(None));
        assert_eq!(s.get_env("KEEP"), Some(Some(OsStr::new("1"))));
        assert_eq!(s.get_env("ERL_AFLAGS"), None);
    }

    #[test]
    fn helper_line_is_captured_across_chunks() {
        let sup = Supervisor::new();
        let tmp = std::env::temp_dir();
        let mut store = ide_mix::TrustStore::in_memory();
        let token = store.trust(&tmp, None).unwrap();
        // A plain run of a short-lived command, only to exercise note_output.
        let erl_like = if cfg!(windows) { "cmd" } else { "true" };
        let args: &[&str] = if cfg!(windows) {
            &["/C", "exit 0"]
        } else {
            &[]
        };
        let mut run = RuntimeRun::start(
            &sup,
            &token,
            &tmp,
            CommandSpec::new(erl_like).args(args),
            &HelperDist::from_ebin(&tmp),
            RunOptions {
                mode: LaunchMode::Plain,
                ..RunOptions::default()
            },
        )
        .unwrap();
        run.note_output(b"compiling...\niridis_hel");
        run.note_output(b"per: not connected, the application runs uninstrumented: x\nmore\n");
        assert_eq!(
            run.helper_diagnostic(),
            Some("not connected, the application runs uninstrumented: x")
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(run.state(), RunState::Exited(_)) && Instant::now() < deadline {
            run.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(run.state(), &RunState::Exited(Some(ExitInfo::Code(0))));
        assert_eq!(run.status().connection, Connection::Ended);
        let r = run.stop(StopOptions::default()).unwrap();
        assert!(r.remaining.is_empty());
    }

    /// An instrumented run whose helper never attaches (here: not a VM at all) times out
    /// into `Uninstrumented::NotConnected`, keeps running, and stops cleanly.
    #[cfg(unix)]
    #[test]
    fn instrumented_run_that_never_attaches_times_out_and_stops() {
        let sup = Supervisor::new();
        let tmp = std::env::temp_dir().join({
            let mut s = String::from("iridis-run-timeout-");
            let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{}", std::process::id()));
            s
        });
        std::fs::create_dir_all(&tmp).unwrap();
        let dist = HelperDist::install(&tmp.join("cache")).unwrap();
        let mut store = ide_mix::TrustStore::in_memory();
        let token = store.trust(&tmp, None).unwrap();
        let mut run = RuntimeRun::start(
            &sup,
            &token,
            &tmp,
            CommandSpec::new("sh").args(["-c", "sleep 30"]),
            &dist,
            RunOptions {
                attach_timeout: Duration::from_millis(300),
                ..RunOptions::default()
            },
        )
        .unwrap();
        assert_eq!(run.state(), &RunState::Starting);
        assert_eq!(run.status().connection, Connection::Connecting);
        run.note_output(
            b"iridis_helper: not connected, the application runs uninstrumented: test\n",
        );
        let state = run.wait_attached(Duration::from_secs(10)).clone();
        assert_eq!(
            state,
            RunState::Uninstrumented(Uninstrumented::NotConnected {
                helper_said: Some(
                    "not connected, the application runs uninstrumented: test".into()
                )
            })
        );
        assert!(!run.poll(), "still running, nothing changed");
        let r = run
            .stop(StopOptions::with_grace(Duration::from_millis(500)))
            .unwrap();
        assert!(r.remaining.is_empty(), "{:?}", r.remaining);
        assert_eq!(run.state(), &RunState::Stopped { remaining: 0 });
        // A missing helper is never injected: the run starts plain and says why.
        let mut run = RuntimeRun::start(
            &sup,
            &token,
            &tmp,
            CommandSpec::new("true"),
            &HelperDist::from_ebin(tmp.join("nothing-here")),
            RunOptions::default(),
        )
        .unwrap();
        assert!(matches!(
            run.state(),
            RunState::Uninstrumented(Uninstrumented::AttachFailed(_))
        ));
        let _ = run.stop(StopOptions::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
