//! Starting, observing and cancelling a `mix test` run (spec TE-02, §8.7).
//!
//! [`ExUnitRunner::start`] binds a framed-channel listener, prepares the formatter, and
//! spawns `mix test <args> --formatter Iridis.ExUnitFormatter --formatter <project's>…`
//! with `MIX_ENV=test` through the project's [`ide_mix::TrustedProject`] token (spec §9.2,
//! G9; ADR 0131): a toolchain not resolved trusted for the run's directory starts nothing
//! ([`StartError::Untrusted`]), and the run is recorded under the grant so revoking trust
//! lists it for stopping. Three background threads feed one
//! bounded queue: the channel (decoded events), the process (stdout/stderr chunks, exit,
//! cancellation) and nothing else. [`Run::next_event`] takes from the queue, folds events
//! into the [`TestRun`] model and returns them, ending with exactly one
//! [`RunEvent::Finished`].

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ide_mix::{ToolKind, Toolchain};
use ide_proc::{
    ExitInfo, OutputRing, OutputView, OwnedProcess, RunId, StdioMode, StopOptions, Supervisor,
};
use ide_runtime::channel::{
    ChannelConfig, ChannelError, Encoding, ErrorCode, Incoming, Listener, Overflow,
};

use crate::debug::{self, DebugRun};
use crate::event::{ENV_PREFIX, Event, PROTOCOL_ID, PROTOCOL_VERSION};
use crate::formatter::{self, FORMATTER_MODULE, FormatterCache, PrepareError, Prepared};
use crate::model::{Outcome, RunRequest, TestRun};
use crate::project::{self, ProjectFormatters};

/// Which output stream a chunk came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    /// stdout (ExUnit's console output).
    Stdout,
    /// stderr (compiler warnings, crash reports).
    Stderr,
}

/// What [`Run::next_event`] returns.
#[derive(Clone, Debug, PartialEq)]
pub enum RunEvent {
    /// Console output, raw bytes in arrival order per stream.
    Output {
        /// Which stream.
        stream: Stream,
        /// The bytes.
        bytes: Vec<u8>,
    },
    /// A test event, already applied to [`Run::model`].
    Test {
        /// The event.
        event: Box<Event>,
        /// When the host received it, µs since the Unix epoch (compare with
        /// [`Event::at_us`] for latency).
        received_us: i64,
    },
    /// Events were lost (DROPPED markers or undecodable payloads).
    Lost(u64),
    /// The run is over; [`Run::model`] is final. Returned exactly once, last.
    Finished(Outcome),
}

/// Options for [`ExUnitRunner::start`].
#[derive(Clone, Debug)]
pub struct RunOptions {
    /// Extra environment for `mix test` (a run configuration's variables).
    pub env: Vec<(OsString, OsString)>,
    /// The project's formatters; `None` detects them ([`project::detect`]).
    pub formatters: Option<ProjectFormatters>,
    /// `ERL_AFLAGS` the run would inherit; `None` reads the IDE's environment.
    pub erl_aflags: Option<OsString>,
    /// Grace period of a cancel before the tree is killed (default 2 s).
    pub cancel_grace: Duration,
    /// How long the run waits for the formatter to connect after `mix test` exits before
    /// it concludes there will be no events (default 500 ms).
    pub connect_grace: Duration,
    /// Console bytes (stdout and stderr interleaved) the run keeps for [`Run::console`];
    /// older output is dropped and counted (default 1 MiB).
    pub console_capacity: usize,
    /// A "Debug test" run (DBG-08): `+D`, the runtime helper, the test-module capture and
    /// `--trace` ([`crate::debug`]). `None` for a plain run.
    pub debug: Option<DebugRun>,
    /// Files whose mtime is set to now just before `mix test` starts, content untouched: a
    /// stale follow-up's saves that Mix's whole-second mtimes could not tell from its
    /// manifest ([`crate::StaleScheduler::take_restamp`], ADR 0630). Empty for other runs.
    pub restamp: Vec<std::path::PathBuf>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            env: Vec::new(),
            formatters: None,
            erl_aflags: None,
            cancel_grace: Duration::from_secs(2),
            connect_grace: Duration::from_millis(500),
            console_capacity: 1 << 20,
            debug: None,
            restamp: Vec::new(),
        }
    }
}

/// Why a run could not start.
#[derive(Debug)]
pub enum StartError {
    /// The toolchain was not resolved trusted for the run's directory (or the trust was
    /// revoked): tests run in trusted projects only. Nothing was started.
    Untrusted,
    /// No `mix` in the toolchain.
    NoMix,
    /// The formatter could not be compiled.
    Prepare(PrepareError),
    /// The formatter path cannot be passed to the VM.
    Inject(formatter::InjectError),
    /// Listener or spawn failed.
    Io(std::io::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Untrusted => f.write_str(
                "this folder is not trusted: trust it to run its tests (nothing was started)",
            ),
            Self::NoMix => f.write_str("mix not found in the toolchain"),
            Self::Prepare(e) => write!(f, "{e}"),
            Self::Inject(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for StartError {}

impl From<std::io::Error> for StartError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Starts test runs. One per IDE; cheap to clone.
#[derive(Clone, Debug)]
pub struct ExUnitRunner {
    sup: Supervisor,
    cache: FormatterCache,
}

impl ExUnitRunner {
    /// A runner spawning through `sup` and compiling the formatter into `cache`.
    pub fn new(sup: Supervisor, cache: FormatterCache) -> Self {
        Self { sup, cache }
    }

    /// Compiles the formatter for `toolchain` if needed (see [`FormatterCache::ensure`]).
    /// Call it in the background when a toolchain is resolved so the first run starts at
    /// once; [`start`](Self::start) calls it too.
    pub fn prepare(&self, toolchain: &Toolchain) -> Result<Prepared, PrepareError> {
        self.cache.ensure(&self.sup, toolchain)
    }

    /// Starts `mix test` for `request`. Returns once the process is spawned; results
    /// arrive through [`Run::next_event`].
    ///
    /// Requires `toolchain` resolved trusted for the project
    /// ([`Toolchain::trusted_for`]`(&request.cwd)`, i.e. `Request::trusted(&token)` with a
    /// token covering `request.cwd`); otherwise returns [`StartError::Untrusted`] before
    /// anything is compiled or spawned. The process is spawned through the token.
    pub fn start(
        &self,
        toolchain: &Toolchain,
        request: RunRequest,
        opts: &RunOptions,
    ) -> Result<Run, StartError> {
        let Some(project) = toolchain.trusted_for(&request.cwd).cloned() else {
            return Err(StartError::Untrusted);
        };
        let prepared = self.prepare(toolchain).map_err(StartError::Prepare)?;
        crate::stale::restamp(&opts.restamp);
        let listener = Listener::bind(ChannelConfig {
            env_prefix: ENV_PREFIX,
            protocol: PROTOCOL_ID,
            protocol_versions: (PROTOCOL_VERSION, PROTOCOL_VERSION),
            encodings: &[Encoding::ETF],
            overflow: Overflow::Block,
            allow_reconnect: false,
            ..ChannelConfig::default()
        })?;
        let formatters = opts
            .formatters
            .clone()
            .unwrap_or_else(|| detect_formatters(&request));
        let mut args: Vec<String> = Vec::with_capacity(request.args.len() + 9);
        args.push("test".to_owned());
        args.extend(request.args.iter().cloned());
        if opts.debug.is_some() {
            debug::with_trace(&mut args);
        }
        args.push("--formatter".to_owned());
        args.push(FORMATTER_MODULE.to_owned());
        if formatters.source != project::FormatterSource::Arguments {
            for f in &formatters.formatters {
                args.push("--formatter".to_owned());
                args.push(f.clone());
            }
        }
        let existing = opts
            .erl_aflags
            .clone()
            .or_else(|| std::env::var_os("ERL_AFLAGS"));
        let inject = match &opts.debug {
            None => formatter::injection_env(&prepared.ebin, existing.as_deref()),
            Some(d) => debug::injection_env(
                &d.helper,
                &prepared.ebin,
                existing.as_deref(),
                &debug::test_files(&request.args),
            ),
        }
        .map_err(StartError::Inject)?;
        let mut spec = toolchain
            .command(ToolKind::Mix)
            .ok_or(StartError::NoMix)?
            .args(&args)
            .cwd(&request.cwd)
            .env("MIX_ENV", "test")
            .stdin(StdioMode::Null)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
        for (k, v) in opts.env.iter().chain(inject.iter()) {
            spec = spec.env(k, v);
        }
        for (k, v) in listener.env_vars() {
            spec = spec.env(k, v);
        }
        if let Some(d) = &opts.debug {
            for (k, v) in &d.channel_env {
                spec = spec.env(k, v);
            }
        }
        let run_id = listener.session_id();
        let process = project.spawn(&self.sup, &spec)?;
        let process_run_id = process.run_id();

        let (tx, rx) = mpsc::sync_channel::<Internal>(4096);
        let cancel = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));

        {
            let tx = tx.clone();
            let exited = exited.clone();
            let grace = opts.connect_grace;
            thread::Builder::new()
                .name("iridis-exunit-channel".into())
                .spawn(move || channel_thread(listener, tx, exited, grace))?;
        }
        {
            let cancel = cancel.clone();
            let grace = opts.cancel_grace;
            thread::Builder::new()
                .name("iridis-exunit-process".into())
                .spawn(move || process_thread(process, tx, cancel, exited, grace))?;
        }

        let mut argv = Vec::with_capacity(args.len() + 1);
        argv.push("mix".to_owned());
        argv.extend(args);
        Ok(Run {
            model: TestRun::new(run_id, request),
            rx,
            cancel,
            formatters,
            argv,
            prepared,
            process_run_id,
            console: OutputRing::new(opts.console_capacity),
            exited: None,
            channel_done: false,
            finished: false,
        })
    }
}

/// The formatters for a request's directory: an umbrella root's union over its apps, an
/// umbrella app's with the root's `config/`, or the project's.
fn detect_formatters(request: &RunRequest) -> ProjectFormatters {
    let dir = &request.cwd;
    if is_umbrella_root(dir) {
        let mut apps: Vec<PathBuf> = std::fs::read_dir(dir.join("apps"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.join("mix.exs").is_file())
                    .collect()
            })
            .unwrap_or_default();
        apps.sort();
        return project::detect_umbrella(dir, &apps, &request.args);
    }
    let root = dir.parent().and_then(Path::parent);
    let config = match root {
        Some(r) if !dir.join("config").is_dir() && is_umbrella_root(r) => Some(r.join("config")),
        _ => None,
    };
    project::detect(dir, config.as_deref(), &request.args)
}

fn is_umbrella_root(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("mix.exs")).is_ok_and(|s| s.contains("apps_path"))
}

/// Cancels a run from any thread.
#[derive(Clone, Debug)]
pub struct Canceller(Arc<AtomicBool>);

impl Canceller {
    /// Requests the stop: graceful, then forced after the grace period. Idempotent.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// One running (or finished) `mix test`.
///
/// Consume events with [`next_event`](Self::next_event) on one thread (the model is not
/// shared); cancel from anywhere with a [`Canceller`]. Dropping a `Run` that has not
/// finished cancels it.
#[derive(Debug)]
pub struct Run {
    model: TestRun,
    rx: Receiver<Internal>,
    cancel: Arc<AtomicBool>,
    formatters: ProjectFormatters,
    argv: Vec<String>,
    prepared: Prepared,
    process_run_id: RunId,
    console: OutputRing,
    exited: Option<(ExitInfo, bool)>,
    channel_done: bool,
    finished: bool,
}

#[derive(Debug)]
enum Internal {
    Output(Stream, Vec<u8>),
    Event(Box<Event>, i64),
    Lost(u64),
    ChannelDone,
    Exited { exit: ExitInfo, cancelled: bool },
}

impl Run {
    /// The model, updated by every event returned so far.
    pub fn model(&self) -> &TestRun {
        &self.model
    }

    /// The command actually spawned (including the IDE's `--formatter` flags), for the
    /// run's details view. The user-facing command is [`TestRun::request`].
    pub fn command_line(&self) -> &[String] {
        &self.argv
    }

    /// The project formatters the run passed to Mix, and where they came from.
    pub fn formatters(&self) -> &ProjectFormatters {
        &self.formatters
    }

    /// The formatter build used (cache directory; whether this run compiled it).
    pub fn prepared(&self) -> &Prepared {
        &self.prepared
    }

    /// The supervisor's run ID of the `mix test` process (for the C-05 queue:
    /// `Reservation::attach_run`, and for revocation lists).
    pub fn process_run_id(&self) -> RunId {
        self.process_run_id
    }

    /// The console output kept so far (stdout and stderr interleaved, in arrival order),
    /// from absolute offset `since`; offsets match [`crate::ConsoleSpan`]. Output older than
    /// [`RunOptions::console_capacity`] is gone, and the view's `truncated` says how much.
    pub fn console(&self, since: u64) -> OutputView<'_> {
        self.console.since(since)
    }

    /// A handle that cancels this run from another thread.
    pub fn canceller(&self) -> Canceller {
        Canceller(self.cancel.clone())
    }

    /// Cancels the run (see [`Canceller::cancel`]); [`RunEvent::Finished`] with
    /// [`Outcome::Cancelled`] follows once the tree is gone.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Whether [`RunEvent::Finished`] has been returned.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// The next event, waiting up to `timeout`; `None` on timeout or after the run
    /// finished.
    pub fn next_event(&mut self, timeout: Duration) -> Option<RunEvent> {
        if self.finished {
            return None;
        }
        let deadline = Instant::now() + timeout;
        loop {
            if self.channel_done
                && let Some((exit, cancelled)) = self.exited
            {
                self.finished = true;
                return Some(RunEvent::Finished(self.model.finish(exit, cancelled)));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let item = match self.rx.recv_timeout(left) {
                Ok(i) => i,
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => {
                    // Both threads gone without reporting: treat as ended.
                    self.channel_done = true;
                    if self.exited.is_none() {
                        self.exited =
                            Some((ExitInfo::Code(-1), self.cancel.load(Ordering::Acquire)));
                    }
                    continue;
                }
            };
            match item {
                Internal::Output(stream, bytes) => {
                    self.console.push(&bytes);
                    self.model.note_output(bytes.len());
                    return Some(RunEvent::Output { stream, bytes });
                }
                Internal::Event(event, received_us) => {
                    self.model.apply(&event);
                    return Some(RunEvent::Test { event, received_us });
                }
                Internal::Lost(n) => {
                    self.model.lost_events += n;
                    return Some(RunEvent::Lost(n));
                }
                Internal::ChannelDone => self.channel_done = true,
                Internal::Exited { exit, cancelled } => self.exited = Some((exit, cancelled)),
            }
        }
    }

    /// Runs to the end, calling `each` for every event, and returns the final model.
    pub fn wait_with(mut self, mut each: impl FnMut(&RunEvent)) -> TestRun {
        while !self.finished {
            if let Some(e) = self.next_event(Duration::from_secs(3600)) {
                each(&e);
            }
        }
        self.model.clone()
    }

    /// Runs to the end and returns the final model.
    pub fn wait(self) -> TestRun {
        self.wait_with(|_| {})
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if !self.finished {
            self.cancel.store(true, Ordering::Release);
        }
    }
}

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as i64)
}

fn channel_thread(
    listener: Listener,
    tx: SyncSender<Internal>,
    exited: Arc<AtomicBool>,
    connect_grace: Duration,
) {
    let mut exited_at: Option<Instant> = None;
    let conn = loop {
        match listener.accept(Duration::from_millis(50)) {
            Ok(c) => break Some(c),
            Err(ChannelError::Timeout) => {
                if exited.load(Ordering::Acquire) {
                    let t = *exited_at.get_or_insert_with(Instant::now);
                    if t.elapsed() >= connect_grace {
                        break None;
                    }
                }
            }
            Err(_) => break None,
        }
    };
    drop(listener);
    if let Some(conn) = conn {
        loop {
            match conn.recv_timeout(Duration::from_millis(200)) {
                Ok(Incoming::Event(m)) => {
                    let received = now_us();
                    let item = match Event::decode(m.method, &m.payload) {
                        Ok(e) => Internal::Event(Box::new(e), received),
                        Err(_) => Internal::Lost(1),
                    };
                    conn.recycle(m);
                    if tx.send(item).is_err() {
                        break;
                    }
                }
                Ok(Incoming::Request(m)) => {
                    let _ = conn.respond_error(
                        m.id,
                        ErrorCode::UNKNOWN_METHOD,
                        "the IDE offers no methods to the formatter",
                        &[],
                    );
                }
                Ok(Incoming::Dropped { count, .. }) => {
                    if tx.send(Internal::Lost(count)).is_err() {
                        break;
                    }
                }
                Ok(Incoming::Cancel { .. }) => {}
                Ok(Incoming::Closed(_)) => break,
                Err(ChannelError::Timeout) => {
                    // The VM is gone but the socket is not closed (a child kept it): stop
                    // after a grace period.
                    if exited.load(Ordering::Acquire) {
                        let t = *exited_at.get_or_insert_with(Instant::now);
                        if t.elapsed() >= Duration::from_secs(3) {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }
    }
    let _ = tx.send(Internal::ChannelDone);
}

fn process_thread(
    mut process: OwnedProcess,
    tx: SyncSender<Internal>,
    cancel: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    cancel_grace: Duration,
) {
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let mut readers = 0;
    if let Some(out) = process.take_stdout() {
        readers += 1;
        spawn_reader(out, Stream::Stdout, tx.clone(), done_tx.clone());
    }
    if let Some(err) = process.take_stderr() {
        readers += 1;
        spawn_reader(err, Stream::Stderr, tx.clone(), done_tx.clone());
    }
    drop(done_tx);
    let mut cancelled = false;
    let exit = loop {
        match process.wait_timeout(Duration::from_millis(20)) {
            Ok(Some(exit)) => break exit,
            Ok(None) => {
                if cancel.load(Ordering::Acquire) {
                    cancelled = true;
                    // Graceful first (SIGTERM: the VM's init:stop), then forced after the
                    // grace period. OTP 27 and 28 VMs take about 1 s to stop on SIGTERM, also
                    // without the formatter (docs/perf/a-11-exunit.md).
                    let report = process.stop(StopOptions::with_grace(cancel_grace));
                    break report
                        .ok()
                        .and_then(|r| r.exit)
                        .unwrap_or(ExitInfo::Code(-1));
                }
            }
            Err(_) => break ExitInfo::Code(-1),
        }
    };
    exited.store(true, Ordering::Release);
    // Output is complete once both pipes close; a grandchild that inherited them (rare)
    // must not hold the run open forever.
    let deadline = Instant::now() + Duration::from_secs(2);
    for _ in 0..readers {
        let left = deadline.saturating_duration_since(Instant::now());
        if done_rx.recv_timeout(left).is_err() {
            break;
        }
    }
    let _ = tx.send(Internal::Exited { exit, cancelled });
}

fn spawn_reader<R: Read + Send + 'static>(
    mut r: R,
    stream: Stream,
    tx: SyncSender<Internal>,
    done: mpsc::Sender<()>,
) {
    let _ = thread::Builder::new()
        .name("iridis-exunit-output".into())
        .spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match r.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx
                            .send(Internal::Output(stream, buf[..n].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
            let _ = done.send(());
        });
}
