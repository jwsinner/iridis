//! The session thread: owns the server process, the open documents (the text the server
//! has), and in-flight requests. Everything that touches them runs here, so there are no
//! locks on documents or requests (ADR 0080).
//!
//! Threads per running server: this one, a reader (stdout → framed envelopes), a writer
//! (frames → stdin, so a server that stops reading never blocks this thread) and a stderr
//! drain (keeps the tail for crash reports).

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ide_proc::{OwnedProcess, Priority, StopOptions};
use lsp_types as lsp;
use serde_json::json;
use serde_json::value::RawValue;

use crate::caps::{Capabilities, SyncKind};
use crate::convert::{self, Ctx, Doc};
use crate::launch::{Launch, Launched};
use crate::pos::{PositionEncoding, TextPos};
use crate::session::{RestartPolicy, SessionConfig, Shared, Waker};
use crate::transport::{self, Envelope, Id};
use crate::types::{
    CompletionList, CompletionTrigger, Event, FileDiagnostics, Hover, Location, LspError,
    MessageLevel, Progress, Status, TextChange,
};
use crate::uri;
use crate::watchdog::{self, Watch, WatchdogPolicy};

/// Session options the thread needs.
pub(crate) struct Options {
    pub settings: Option<serde_json::Value>,
    pub restart: RestartPolicy,
    pub request_timeout: Duration,
    pub initialize_timeout: Duration,
    pub waker: Option<Waker>,
    pub watchdog: WatchdogPolicy,
    pub engine_lock: bool,
    /// The engine lock's times (ADRs 1232, 1260).
    pub engine: crate::engine::EngineTimes,
}

impl From<&SessionConfig> for Options {
    fn from(c: &SessionConfig) -> Self {
        Self {
            settings: c.settings.clone(),
            restart: c.restart,
            request_timeout: c.request_timeout,
            initialize_timeout: c.initialize_timeout,
            waker: c.waker.clone(),
            watchdog: c.watchdog,
            engine_lock: c.engine_lock,
            engine: crate::engine::EngineTimes::default(),
        }
    }
}

/// Bound on `shutdown` and on the wait for exit after `exit`.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);
/// Kept from the server's stderr for crash reports.
const STDERR_TAIL: usize = 8 * 1024;

pub(crate) enum Msg {
    Cmd(Command),
    Incoming {
        generation: u64,
        env: Envelope,
    },
    Closed {
        generation: u64,
        error: Option<String>,
    },
}

pub(crate) enum Command {
    Open {
        path: PathBuf,
        version: i32,
        text: String,
    },
    Change {
        path: PathBuf,
        version: i32,
        changes: Vec<TextChange>,
    },
    Save {
        path: PathBuf,
    },
    Close {
        path: PathBuf,
    },
    Request(Box<RequestCmd>),
    /// A client notification with raw params (sent only while a server is ready).
    Notify {
        method: String,
        params: serde_json::Value,
    },
    Cancel {
        ticket: u64,
    },
    Priority(Priority),
    Restart {
        consent: bool,
    },
    Stop,
}

pub(crate) struct RequestCmd {
    pub ticket: u64,
    pub kind: ReqKind,
    pub reply: Reply,
}

pub(crate) enum ReqKind {
    Definition {
        path: PathBuf,
        version: i32,
        pos: TextPos,
    },
    Hover {
        path: PathBuf,
        version: i32,
        pos: TextPos,
    },
    Completion {
        path: PathBuf,
        version: i32,
        pos: TextPos,
        trigger: CompletionTrigger,
    },
    References {
        path: PathBuf,
        version: i32,
        pos: TextPos,
        include_declaration: bool,
    },
    Formatting {
        path: PathBuf,
        version: i32,
        options: crate::types::FormatOptions,
    },
    CodeActions {
        path: PathBuf,
        version: i32,
        range: crate::pos::TextRange,
    },
    Raw {
        method: String,
        params: serde_json::Value,
    },
}

/// Where a result goes; typed per request kind.
pub(crate) enum Reply {
    Definition(Sender<Result<Vec<Location>, LspError>>),
    Hover(Sender<Result<Option<Hover>, LspError>>),
    Completion(Sender<Result<CompletionList, LspError>>),
    References(Sender<Result<Vec<Location>, LspError>>),
    Formatting(Sender<Result<Option<String>, LspError>>),
    CodeActions(Sender<Result<Vec<crate::types::CodeAction>, LspError>>),
    Raw(Sender<Result<serde_json::Value, LspError>>),
}

impl Reply {
    fn fail(self, e: LspError) {
        // A dropped ticket is not an error: the caller lost interest.
        match self {
            Reply::Definition(t) => drop(t.send(Err(e))),
            Reply::Hover(t) => drop(t.send(Err(e))),
            Reply::Completion(t) => drop(t.send(Err(e))),
            Reply::References(t) => drop(t.send(Err(e))),
            Reply::Formatting(t) => drop(t.send(Err(e))),
            Reply::CodeActions(t) => drop(t.send(Err(e))),
            Reply::Raw(t) => drop(t.send(Err(e))),
        }
    }
}

/// Request kinds that supersede each other per document.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Definition,
    Hover,
    Completion,
    References,
    Formatting,
    CodeActions,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Definition => "definition",
            Kind::Hover => "hover",
            Kind::Completion => "completion",
            Kind::References => "references",
            Kind::Formatting => "formatting",
            Kind::CodeActions => "code actions",
        }
    }
}

struct PendingReq {
    ticket: u64,
    /// Document and version the request was made at.
    doc: Option<(PathBuf, i32)>,
    kind: Option<Kind>,
    reply: Reply,
    deadline: Instant,
}

enum Phase {
    Initializing { id: i64, deadline: Instant },
    Ready { since: Instant },
    ShuttingDown { id: i64, deadline: Instant },
    Exiting { deadline: Instant },
}

struct Server {
    generation: u64,
    process: Option<OwnedProcess>,
    writer: Sender<Vec<u8>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    spawned: Instant,
    phase: Phase,
    semantic_reported: bool,
    /// Stuck-or-looping detection for this process (ADR 1082).
    watch: Watch,
    cpu: Option<crate::launch::CpuProbe>,
    /// Held from the spawn until the engine node has started or failed (ADR 1232), or the
    /// start stopped moving (ADR 1260); taken again when this Expert starts its engine again.
    /// Dropped with the server.
    engine: Option<Hold>,
    /// The engine failure already reported for this process; cleared when a later engine
    /// start in it goes cleanly (ADR 1261).
    engine_failed: bool,
    /// While an engine start ("Starting engine node") is open: whether a failure line came.
    engine_start: Option<bool>,
    /// A clean engine start after a failure ended: the engine counts as running at this
    /// time unless a failure line comes first (ADR 1261).
    recover_at: Option<Instant>,
}

/// The engine lock while held, and how its start is moving (ADR 1260).
struct Hold {
    _lock: crate::engine::EngineLock,
    /// When it was taken.
    at: Instant,
    /// The start's last sign of work: taken, a `$/progress` from Expert, or a busy CPU
    /// sample.
    moved: Instant,
    /// The last CPU sample of Expert's processes, and the next one's time.
    cpu: Option<Duration>,
    next_check: Instant,
}

impl Hold {
    fn new(lock: crate::engine::EngineLock, now: Instant, check_every: Duration) -> Self {
        Self {
            _lock: lock,
            at: now,
            moved: now,
            cpu: None,
            next_check: now + check_every,
        }
    }
}

/// The CPU time so far of a server's processes (Linux), for the watchdog and the engine
/// lock.
fn tree_cpu(s: &mut Server) -> Option<Duration> {
    match (&mut s.cpu, &s.process) {
        (Some(f), _) => f(),
        (None, Some(p)) => p
            .live_processes()
            .ok()
            .and_then(|ps| watchdog::cpu_time(&ps.iter().map(|p| p.pid).collect::<Vec<_>>())),
        (None, None) => None,
    }
}

impl Server {
    fn ready(&self) -> bool {
        matches!(self.phase, Phase::Ready { .. })
    }
}

pub(crate) fn spawn(
    launcher: Box<dyn Launch>,
    root: PathBuf,
    opts: Options,
    inbox_tx: Sender<Msg>,
    inbox: Receiver<Msg>,
    events: Sender<Event>,
    shared: Arc<Shared>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("iridis-lsp".into())
        .spawn(move || {
            Actor {
                launcher,
                root_uri: uri::path_to_uri(&root),
                root,
                opts,
                inbox_tx,
                inbox,
                events,
                shared,
                server: None,
                generation: 0,
                attempt: 0,
                prepared: false,
                failed: false,
                stopping: false,
                done: false,
                restarts: 0,
                restart_at: None,
                docs: HashMap::new(),
                published: HashMap::new(),
                pending: HashMap::new(),
                next_id: 0,
                caps: None,
                encoding: PositionEncoding::Utf16,
                progress: HashMap::new(),
                priority: Priority::Normal,
                lock_wait: None,
            }
            .run()
        })
}

struct Actor {
    launcher: Box<dyn Launch>,
    root: PathBuf,
    root_uri: String,
    opts: Options,
    inbox_tx: Sender<Msg>,
    inbox: Receiver<Msg>,
    events: Sender<Event>,
    shared: Arc<Shared>,
    server: Option<Server>,
    generation: u64,
    attempt: u32,
    prepared: bool,
    /// Gave up (provisioning, spawn, initialize or restart policy) until a restart command.
    failed: bool,
    stopping: bool,
    done: bool,
    restarts: u32,
    restart_at: Option<Instant>,
    docs: HashMap<PathBuf, Doc>,
    /// The server's last diagnostics per file, as it sent them: a code-action request's
    /// context (ADR 0860).
    published: HashMap<PathBuf, Vec<lsp::Diagnostic>>,
    pending: HashMap<i64, PendingReq>,
    next_id: i64,
    caps: Option<Arc<Capabilities>>,
    encoding: PositionEncoding,
    /// Active progress tokens → title.
    progress: HashMap<String, String>,
    priority: Priority,
    /// Waiting since then for another session's engine lock (ADR 1232).
    lock_wait: Option<Instant>,
}

impl Actor {
    fn run(mut self) {
        self.start_server();
        while !self.done {
            let now = Instant::now();
            let msg = match self.next_deadline() {
                Some(d) => match self.inbox.recv_timeout(d.saturating_duration_since(now)) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match self.inbox.recv() {
                    Ok(m) => Some(m),
                    Err(_) => break,
                },
            };
            if let Some(m) = msg {
                self.handle(m);
            }
            self.tick(Instant::now());
        }
        if !self.done {
            self.finish();
        }
    }

    // ---- output ------------------------------------------------------------------------

    fn wake(&self) {
        if let Some(w) = &self.opts.waker {
            w();
        }
    }

    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
        self.wake();
    }

    fn log(&self, level: MessageLevel, text: impl Into<String>) {
        self.emit(Event::Log {
            level,
            text: text.into(),
        });
    }

    /// Sends `path` to the server again (`didClose`, then `didOpen` at the same version with
    /// the client's text): its copy looked out of sync (ADR 1083).
    fn resync(&self, path: &std::path::Path, why: &str) {
        let Some(d) = self.docs.get(path) else { return };
        self.log(
            MessageLevel::Warning,
            format!(
                "formatting {} discarded: the server's copy looks out of sync ({why}); sending the document again",
                path.display()
            ),
        );
        if self.ready() {
            self.notify(
                "textDocument/didClose",
                json!({"textDocument": {"uri": uri::path_to_uri(path)}}),
            );
            self.notify("textDocument/didOpen", did_open(path, d));
        }
    }

    /// Logs the items of one message that were dropped as malformed (EXP-05).
    fn log_dropped(&self, what: &str, dropped: Vec<String>) {
        if dropped.is_empty() {
            return;
        }
        let n = dropped.len();
        self.log(
            MessageLevel::Warning,
            format!(
                "{what}: {n} malformed item(s) from the server dropped, the rest kept: {}",
                dropped.join("; ")
            ),
        );
    }

    fn write(&self, v: &serde_json::Value) {
        if let Some(s) = &self.server {
            let mut frame = Vec::new();
            let body = serde_json::to_vec(v).expect("JSON values serialize");
            transport::write_message(&mut frame, &body).expect("writes to a Vec succeed");
            let _ = s.writer.send(frame);
        }
    }

    fn notify(&self, method: &str, params: serde_json::Value) {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn send_request(&mut self, method: &str, params: serde_json::Value) -> i64 {
        self.next_id += 1;
        let id = self.next_id;
        self.write_request(id, method, params);
        id
    }

    fn write_request(&self, id: i64, method: &str, params: serde_json::Value) {
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }

    fn respond(&self, id: &Id, result: serde_json::Value) {
        self.write(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    // ---- lifecycle ---------------------------------------------------------------------

    fn ready(&self) -> bool {
        self.server.as_ref().is_some_and(Server::ready)
    }

    fn start_server(&mut self) {
        self.restart_at = None;
        if !self.prepared {
            let shared = self.shared.clone();
            let events = self.events.clone();
            let waker = self.opts.waker.clone();
            let mut emit = |e: Event| {
                let _ = events.send(e);
                if let Some(w) = &waker {
                    w();
                }
                !shared.stop.load(Ordering::Relaxed)
            };
            match self.launcher.prepare(&mut emit) {
                Ok(()) => self.prepared = true,
                Err(f) => {
                    self.failed = true;
                    self.emit(Event::Status(Status::Failed(Arc::new(f))));
                    return;
                }
            }
        }
        if self.shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let Some(engine) = self.take_engine_lock() else {
            self.restart_at = Some(Instant::now() + self.opts.engine.retry);
            return;
        };
        self.generation += 1;
        self.attempt += 1;
        let generation = self.generation;
        // Starts the Expert toolchain span (spawn to first definition; ADR 0111).
        ide_perf::mark(ide_perf::Phase::ExpertSpawned);
        let launched = match self.launcher.launch() {
            Ok(l) => l,
            Err(e) => {
                self.failed = true;
                self.emit(Event::Status(Status::Failed(Arc::new(
                    crate::types::Failure::Spawn(e.to_string()),
                ))));
                return;
            }
        };
        let Launched {
            stdin,
            stdout,
            stderr,
            mut process,
            cpu,
        } = launched;
        if let Some(p) = &process {
            self.shared.pid.store(p.pid(), Ordering::Relaxed);
        }
        if self.priority != Priority::Normal
            && let Some(p) = process.as_mut()
        {
            let _ = p.lower_priority(self.priority);
        }
        let writer = spawn_writer(stdin);
        spawn_reader(stdout, generation, self.inbox_tx.clone());
        let tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(e) = stderr {
            spawn_stderr(e, tail.clone());
        }
        self.next_id += 1;
        let id = self.next_id;
        self.server = Some(Server {
            generation,
            process,
            writer,
            stderr: tail,
            spawned: Instant::now(),
            phase: Phase::Initializing {
                id,
                deadline: Instant::now() + self.opts.initialize_timeout,
            },
            semantic_reported: false,
            watch: Watch::new(self.opts.watchdog, Instant::now()),
            cpu,
            engine: engine.map(|l| Hold::new(l, Instant::now(), self.opts.engine.check_every)),
            engine_failed: false,
            engine_start: None,
            recover_at: None,
        });
        self.write_request(id, "initialize", self.initialize_params());
        self.emit(Event::Status(Status::Starting {
            attempt: self.attempt,
        }));
    }

    /// Expert's engine lock for the next spawn (ADR 1232): `Some(Some(lock))` taken,
    /// `Some(None)` go ahead without one (off, no cache folder, an I/O error, or waited
    /// [`crate::engine::WAIT_MAX`]), `None` another session holds it: try again shortly.
    fn take_engine_lock(&mut self) -> Option<Option<crate::engine::EngineLock>> {
        let dir = if self.opts.engine_lock {
            self.launcher.engine_lock_dir()
        } else {
            None
        };
        let Some(dir) = dir else {
            return Some(None);
        };
        match crate::engine::EngineLock::try_take(&dir) {
            Ok(Some(l)) => {
                if let Some(since) = self.lock_wait.take() {
                    self.log(
                        MessageLevel::Info,
                        format!(
                            "engine lock taken after waiting {:.1} s for another Expert's engine start",
                            since.elapsed().as_secs_f64()
                        ),
                    );
                }
                Some(Some(l))
            }
            Ok(None) => {
                let now = Instant::now();
                let since = match self.lock_wait {
                    Some(t) => t,
                    None => {
                        self.lock_wait = Some(now);
                        self.emit(Event::EngineWaiting);
                        now
                    }
                };
                if now.duration_since(since) < self.opts.engine.wait_max {
                    return None;
                }
                self.lock_wait = None;
                self.log(
                    MessageLevel::Warning,
                    "another Expert held the engine lock too long; starting without it",
                );
                Some(None)
            }
            Err(e) => {
                self.lock_wait = None;
                self.log(
                    MessageLevel::Warning,
                    format!(
                        "engine lock in {} not taken ({e}); starting without it",
                        dir.display()
                    ),
                );
                Some(None)
            }
        }
    }

    /// Lets the engine lock go (the engine started or failed, or it was held too long).
    fn release_engine(&mut self, why: &str) {
        if let Some(s) = &mut self.server
            && let Some(h) = s.engine.take()
        {
            let held = h.at.elapsed().as_secs_f64();
            self.log(
                MessageLevel::Info,
                format!("engine lock released after {held:.1} s: {why}"),
            );
        }
    }

    /// An Expert message or log line (any level: Expert 0.2.6 logs these at error, and
    /// shows "Engine build failed for …" as an error) that says its engine did not build or
    /// start: reported once per process, and the lock goes.
    fn check_engine_failure(&mut self, text: &str) {
        let Some(line) = crate::engine::failure(text) else {
            return;
        };
        let Some(s) = self.server.as_mut() else {
            return;
        };
        if let Some(failed) = &mut s.engine_start {
            *failed = true;
        }
        s.recover_at = None;
        let reported = std::mem::replace(&mut s.engine_failed, true);
        // A lock taken again for a restart (ADR 1260) goes on that start's failure too,
        // though the failure is reported only once (ADR 1281).
        self.release_engine("the engine failed");
        if reported {
            return;
        }
        let reason = line.chars().take(300).collect::<String>();
        self.emit(Event::EngineFailed { reason });
    }

    /// The held engine lock's checks (ADR 1260), and a pending recovery (ADR 1261).
    fn check_engine(&mut self, now: Instant) {
        let t = self.opts.engine;
        let Some(s) = self.server.as_mut() else {
            return;
        };
        if s.recover_at.is_some_and(|at| at <= now) {
            s.recover_at = None;
            s.engine_failed = false;
            self.log(
                MessageLevel::Info,
                "Expert started its engine again with no failure: its engine runs",
            );
            self.emit(Event::EngineRecovered);
        }
        let Some(s) = self.server.as_mut() else {
            return;
        };
        let Some(h) = s.engine.as_mut() else {
            return;
        };
        if now >= h.next_check {
            h.next_check = now + t.check_every;
            let last = h.cpu;
            let cpu = tree_cpu(s);
            let Some(h) = s.engine.as_mut() else {
                return;
            };
            if let (Some(from), Some(to)) = (last, cpu)
                && crate::engine::busy(from, to, t.check_every)
            {
                h.moved = now;
            }
            h.cpu = cpu.or(h.cpu);
        }
        let Some(h) = s.engine.as_ref() else {
            return;
        };
        if now.duration_since(h.at) >= t.hold_max {
            self.release_engine("held for the longest an engine start may take");
        } else if now.duration_since(h.moved) >= t.quiet_max {
            let quiet = now.duration_since(h.moved).as_secs();
            self.release_engine(&format!(
                "the engine start showed no progress for {quiet} s"
            ));
        }
    }

    /// Expert began an engine start ("Starting engine node"). A start after the first (Expert
    /// starts its engine node again when it goes down) takes the lock again if it is free
    /// (ADR 1260); it cannot wait, Expert is already starting.
    fn engine_start_began(&mut self, now: Instant) {
        let check_every = self.opts.engine.check_every;
        let dir = (self.opts.engine_lock
            && self.server.as_ref().is_some_and(|s| s.engine.is_none()))
        .then(|| self.launcher.engine_lock_dir())
        .flatten();
        let Some(s) = self.server.as_mut() else {
            return;
        };
        s.engine_start = Some(false);
        s.recover_at = None;
        let Some(dir) = dir else {
            return;
        };
        match crate::engine::EngineLock::try_take(&dir) {
            Ok(Some(l)) => {
                s.engine = Some(Hold::new(l, now, check_every));
                self.log(
                    MessageLevel::Info,
                    "engine lock taken again: Expert is starting its engine again",
                );
            }
            Ok(None) => self.log(
                MessageLevel::Warning,
                "Expert is starting its engine again while another Expert holds the engine lock",
            ),
            Err(e) => self.log(
                MessageLevel::Warning,
                format!("engine lock in {} not taken ({e})", dir.display()),
            ),
        }
    }

    /// Expert's engine start ended. After a failure, a start with no failure line arms the
    /// recovery (ADR 1261).
    fn engine_start_ended(&mut self, now: Instant) {
        let settle = self.opts.engine.settle;
        if let Some(s) = self.server.as_mut()
            && s.engine_start.take() == Some(false)
            && s.engine_failed
        {
            s.recover_at = Some(now + settle);
        }
        self.release_engine("the engine node started");
    }

    fn initialize_params(&self) -> serde_json::Value {
        let name = self
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "workspace".into());
        json!({
            "processId": std::process::id(),
            "clientInfo": {"name": "Iridis", "version": env!("CARGO_PKG_VERSION")},
            "rootUri": self.root_uri,
            "rootPath": self.root.to_string_lossy(),
            "workspaceFolders": [{"uri": self.root_uri, "name": name}],
            "capabilities": {
                "general": {"positionEncodings": ["utf-8", "utf-16"]},
                "window": {"workDoneProgress": true, "showMessage": {}},
                "workspace": {
                    "workspaceFolders": true,
                    "configuration": false,
                    "didChangeConfiguration": {"dynamicRegistration": false},
                    "applyEdit": false
                },
                "textDocument": {
                    "synchronization": {"dynamicRegistration": false, "didSave": true,
                                        "willSave": false, "willSaveWaitUntil": false},
                    "definition": {"linkSupport": true},
                    "hover": {"contentFormat": ["markdown", "plaintext"]},
                    "completion": {
                        "completionItem": {
                            "snippetSupport": true,
                            "documentationFormat": ["markdown", "plaintext"],
                            "labelDetailsSupport": true,
                            "insertReplaceSupport": false
                        },
                        "contextSupport": true
                    },
                    "publishDiagnostics": {"versionSupport": true, "relatedInformation": false},
                    "codeAction": {
                        "codeActionLiteralSupport": {"codeActionKind": {"valueSet": [
                            "quickfix", "refactor", "refactor.extract", "refactor.inline",
                            "refactor.rewrite", "source", "source.organizeImports"
                        ]}},
                        "isPreferredSupport": true,
                        "disabledSupport": true
                    }
                }
            }
        })
    }

    fn on_initialized(&mut self, result: Option<&RawValue>) {
        let init: Result<lsp::InitializeResult, _> = match result {
            Some(r) => serde_json::from_str(r.get()),
            None => Err(serde::de::Error::custom("null result")),
        };
        let init = match init {
            Ok(i) => i,
            Err(e) => return self.give_up(crate::types::Failure::Initialize(e.to_string())),
        };
        let caps = Arc::new(Capabilities::from_initialize(init));
        self.encoding = caps.position_encoding;
        self.caps = Some(caps.clone());
        self.notify("initialized", json!({}));
        if let Some(s) = self.opts.settings.clone() {
            self.notify("workspace/didChangeConfiguration", json!({ "settings": s }));
        }
        let mut docs: Vec<_> = self.docs.iter().collect();
        docs.sort_by(|a, b| a.0.cmp(b.0));
        let opens: Vec<_> = docs.into_iter().map(|(p, d)| did_open(p, d)).collect();
        for o in opens {
            self.notify("textDocument/didOpen", o);
        }
        if let Some(s) = &mut self.server {
            s.phase = Phase::Ready {
                since: Instant::now(),
            };
        }
        ide_perf::mark(ide_perf::Phase::ExpertInitialized);
        self.emit(Event::Status(Status::Ready(caps)));
    }

    /// Kills the current server's process tree (if any) without counting a crash.
    /// Returns its exit description and the tail of its stderr.
    fn kill_server(&mut self) -> Option<(String, String)> {
        let s = self.server.take()?;
        self.shared.pid.store(0, Ordering::Relaxed);
        let mut exit = "exited".to_owned();
        if let Some(mut p) = s.process {
            // The root has usually exited already; this reaps it and kills what is left
            // of the tree (Expert's engine node).
            let opts = StopOptions {
                grace: Duration::ZERO,
                kill_wait: Duration::from_secs(2),
                resend: None,
            };
            if let Ok(r) = p.stop(opts)
                && let Some(e) = r.exit
            {
                exit = format!("{e:?}");
            }
        }
        self.end_progress();
        let tail = s
            .stderr
            .lock()
            .map(|t| String::from_utf8_lossy(&t).trim_end().to_owned())
            .unwrap_or_default();
        Some((exit, tail))
    }

    fn fail_all(&mut self, e: LspError) {
        for (_, p) in self.pending.drain() {
            p.reply.fail(e.clone());
        }
        self.wake();
    }

    fn end_progress(&mut self) {
        let tokens: Vec<_> = self.progress.drain().collect();
        for (token, title) in tokens {
            self.emit(Event::Progress(Progress {
                token,
                title,
                message: None,
                percentage: None,
                done: true,
            }));
        }
    }

    fn give_up(&mut self, f: crate::types::Failure) {
        self.kill_server();
        self.fail_all(LspError::NotReady);
        self.failed = true;
        self.emit(Event::Status(Status::Failed(Arc::new(f))));
    }

    /// The server's output closed (it exited or crashed) or initialize timed out.
    fn server_gone(&mut self, why: &str) {
        let uptime = self.server.as_ref().and_then(|s| match s.phase {
            Phase::Ready { since } => Some(since.elapsed()),
            _ => None,
        });
        let (exit, tail) = self.kill_server().unwrap_or_default();
        self.fail_all(LspError::ServerCrashed);
        if uptime.is_some_and(|u| u >= self.opts.restart.healthy_after) {
            self.restarts = 0;
        }
        let reason = format!("{why} ({exit})");
        if self.restarts < self.opts.restart.max_restarts {
            let delay = self.opts.restart.delay(self.restarts);
            self.restarts += 1;
            self.restart_at = Some(Instant::now() + delay);
            self.emit(Event::Status(Status::Crashed {
                reason,
                stderr_tail: tail,
                restart_in: Some(delay),
            }));
        } else {
            self.emit(Event::Status(Status::Crashed {
                reason,
                stderr_tail: tail,
                restart_in: None,
            }));
            self.failed = true;
            self.emit(Event::Status(Status::Failed(Arc::new(
                crate::types::Failure::GaveUp {
                    restarts: self.restarts,
                },
            ))));
        }
    }

    fn stop(&mut self) {
        if self.stopping {
            return;
        }
        self.stopping = true;
        self.restart_at = None;
        self.fail_all(LspError::Stopped);
        if self.ready() {
            let id = self.send_request("shutdown", serde_json::Value::Null);
            if let Some(s) = &mut self.server {
                s.phase = Phase::ShuttingDown {
                    id,
                    deadline: Instant::now() + SHUTDOWN_WAIT,
                };
            }
        } else {
            self.finish();
        }
    }

    fn finish(&mut self) {
        if let Some(s) = self.server.take() {
            self.shared.pid.store(0, Ordering::Relaxed);
            drop(s.writer); // closes stdin
            if let Some(mut p) = s.process {
                // Normally exited already after `exit`; otherwise this kills the tree.
                let _ = p.stop(StopOptions {
                    grace: Duration::from_millis(300),
                    kill_wait: Duration::from_secs(2),
                    resend: None,
                });
            }
        }
        self.end_progress();
        self.fail_all(LspError::Stopped);
        self.done = true;
        self.emit(Event::Status(Status::Stopped));
    }

    fn next_deadline(&self) -> Option<Instant> {
        let mut d = self.restart_at;
        let mut min = |t: Instant| d = Some(d.map_or(t, |x: Instant| x.min(t)));
        if let Some(s) = &self.server {
            match s.phase {
                Phase::Initializing { deadline, .. }
                | Phase::ShuttingDown { deadline, .. }
                | Phase::Exiting { deadline } => min(deadline),
                Phase::Ready { .. } => min(s.watch.next_check),
            }
            if let Some(h) = &s.engine {
                let t = &self.opts.engine;
                min(h.at + t.hold_max);
                min(h.moved + t.quiet_max);
                min(h.next_check);
            }
            if let Some(t) = s.recover_at {
                min(t);
            }
        }
        for p in self.pending.values() {
            min(p.deadline);
        }
        d
    }

    fn tick(&mut self, now: Instant) {
        if self.restart_at.is_some_and(|t| t <= now) && !self.stopping {
            self.start_server();
        }
        self.check_engine(now);
        if let Some(s) = &self.server {
            match s.phase {
                Phase::Initializing { deadline, .. } if deadline <= now => {
                    self.server_gone("Expert did not answer initialize in time");
                }
                Phase::ShuttingDown { deadline, .. } | Phase::Exiting { deadline }
                    if deadline <= now && self.stopping =>
                {
                    self.finish();
                }
                _ => {}
            }
        }
        let expired: Vec<i64> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(s) = &mut self.server {
                s.watch.timed_out();
            }
            self.cancel_id(id, LspError::Timeout);
        }
        self.check_watchdog(now);
    }

    /// Asks the watchdog, every `check_every` while a server is ready, and reports a change
    /// of verdict (ADR 1082).
    fn check_watchdog(&mut self, now: Instant) {
        let waiting = !self.pending.is_empty();
        let Some(s) = self.server.as_mut().filter(|s| s.ready()) else {
            return;
        };
        if now < s.watch.next_check {
            return;
        }
        s.watch.next_check = now + self.opts.watchdog.check_every;
        let cpu = tree_cpu(s);
        if let Some(c) = cpu {
            s.watch.cpu_sample(now, c);
        }
        let verdict = s.watch.verdict(now, waiting);
        if verdict == s.watch.reported {
            return;
        }
        let was = std::mem::replace(&mut s.watch.reported, verdict.clone());
        match verdict {
            Some(reason) if was.is_none() => {
                self.log(
                    MessageLevel::Warning,
                    format!("Expert looks stuck: {reason}"),
                );
                self.emit(Event::Stuck { reason });
                self.release_engine("Expert looks stuck");
            }
            Some(_) => {}
            None => {
                self.log(MessageLevel::Info, "Expert is moving again");
                self.emit(Event::Unstuck);
            }
        }
    }

    fn cancel_id(&mut self, id: i64, e: LspError) {
        if let Some(p) = self.pending.remove(&id) {
            p.reply.fail(e);
            self.wake();
            self.notify("$/cancelRequest", json!({ "id": id }));
        }
    }

    // ---- messages ----------------------------------------------------------------------

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Cmd(c) => self.command(c),
            Msg::Incoming { generation, env } => {
                if self
                    .server
                    .as_ref()
                    .is_some_and(|s| s.generation == generation)
                {
                    self.incoming(env);
                }
            }
            Msg::Closed { generation, error } => {
                if !self
                    .server
                    .as_ref()
                    .is_some_and(|s| s.generation == generation)
                {
                    return;
                }
                if self.stopping {
                    self.finish();
                } else {
                    let why = match error {
                        Some(e) => format!("Expert's output failed: {e}"),
                        None => "Expert exited".to_owned(),
                    };
                    self.server_gone(&why);
                }
            }
        }
    }

    fn command(&mut self, c: Command) {
        match c {
            Command::Open {
                path,
                version,
                text,
            } => {
                if self.docs.contains_key(&path) && self.ready() {
                    self.notify(
                        "textDocument/didClose",
                        json!({"textDocument": {"uri": uri::path_to_uri(&path)}}),
                    );
                }
                self.make_stale(&path, i32::MAX);
                let doc = Doc::new(version, text);
                if self.ready() {
                    self.notify("textDocument/didOpen", did_open(&path, &doc));
                }
                self.docs.insert(path, doc);
            }
            Command::Change {
                path,
                version,
                changes,
            } => self.change(path, version, changes),
            Command::Save { path } => {
                if let Some(s) = &mut self.server {
                    s.watch.edited(Instant::now());
                }
                if let (true, Some(d)) = (self.ready(), self.docs.get(&path)) {
                    let mut p = json!({"textDocument": {"uri": uri::path_to_uri(&path)}});
                    if self.caps.as_ref().is_some_and(|c| c.save_includes_text) {
                        p["text"] = json!(d.text);
                    }
                    self.notify("textDocument/didSave", p);
                }
            }
            Command::Close { path } => {
                if self.docs.remove(&path).is_some() {
                    self.make_stale(&path, i32::MAX);
                    if self.ready() {
                        self.notify(
                            "textDocument/didClose",
                            json!({"textDocument": {"uri": uri::path_to_uri(&path)}}),
                        );
                    }
                }
            }
            Command::Request(r) => self.request(*r),
            Command::Notify { method, params } => {
                if self.ready() {
                    self.notify(&method, params);
                }
            }
            Command::Cancel { ticket } => {
                if let Some(id) = self
                    .pending
                    .iter()
                    .find(|(_, p)| p.ticket == ticket)
                    .map(|(id, _)| *id)
                {
                    self.cancel_id(id, LspError::Cancelled);
                }
            }
            Command::Priority(p) => {
                self.priority = p;
                if let Some(proc_) = self.server.as_mut().and_then(|s| s.process.as_mut()) {
                    let r = if p == Priority::Normal {
                        proc_.restore_priority()
                    } else {
                        proc_.lower_priority(p)
                    };
                    if let Err(e) = r {
                        self.log(
                            MessageLevel::Warning,
                            format!("Could not change Expert's priority: {e}"),
                        );
                    }
                }
            }
            Command::Restart { consent } => {
                if self.stopping {
                    return;
                }
                if consent {
                    self.launcher.grant_consent();
                }
                self.kill_server();
                self.fail_all(LspError::Cancelled);
                self.failed = false;
                self.restarts = 0;
                self.attempt = 0;
                self.start_server();
            }
            Command::Stop => self.stop(),
        }
    }

    /// Fails requests on `path` made at versions below `version` as stale and cancels them
    /// at the server.
    fn make_stale(&mut self, path: &PathBuf, version: i32) {
        let ids: Vec<i64> = self
            .pending
            .iter()
            .filter(|(_, p)| {
                p.doc
                    .as_ref()
                    .is_some_and(|(dp, v)| dp == path && *v < version)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.cancel_id(id, LspError::Stale);
        }
    }

    fn change(&mut self, path: PathBuf, version: i32, changes: Vec<TextChange>) {
        let encoding = self.encoding;
        let Some(doc) = self.docs.get_mut(&path) else {
            self.log(
                MessageLevel::Warning,
                format!("change for {} ignored: not open", path.display()),
            );
            return;
        };
        if version <= doc.version {
            let cur = doc.version;
            self.log(
                MessageLevel::Warning,
                format!(
                    "change for {} ignored: version {version} is not newer than {cur}",
                    path.display()
                ),
            );
            return;
        }
        let mut content = Vec::with_capacity(changes.len());
        for ch in changes {
            match ch.range {
                None => {
                    doc.text = ch.text.clone();
                    content.push(json!({ "text": ch.text }));
                }
                Some(r) => {
                    let (span, start, end, sent) = crate::pos::incremental_change(
                        &doc.text, &doc.index, r, &ch.text, encoding,
                    );
                    doc.text.replace_range(span, &sent);
                    content.push(json!({
                        "range": {
                            "start": {"line": start.line, "character": start.character},
                            "end": {"line": end.line, "character": end.character}
                        },
                        "text": sent
                    }));
                }
            }
            doc.index = crate::pos::LineIndex::new(&doc.text);
        }
        doc.version = version;
        if let Some(s) = &mut self.server {
            s.watch.edited(Instant::now());
        }
        self.make_stale(&path, version);
        if !self.ready() {
            return;
        }
        let sync = self.caps.as_ref().map_or(SyncKind::Full, |c| c.sync);
        let changes = match sync {
            SyncKind::None => return,
            SyncKind::Full => json!([{ "text": self.docs[&path].text }]),
            SyncKind::Incremental => serde_json::Value::Array(content),
        };
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": uri::path_to_uri(&path), "version": version},
                "contentChanges": changes
            }),
        );
    }

    fn request(&mut self, r: RequestCmd) {
        if self.stopping {
            return r.reply.fail(LspError::Stopped);
        }
        if !self.ready() {
            return r.reply.fail(LspError::NotReady);
        }
        let (method, params, doc, kind): (
            String,
            serde_json::Value,
            Option<(PathBuf, i32)>,
            Option<Kind>,
        ) = match r.kind {
            ReqKind::Raw { method, params } => (method, params, None, None),
            ReqKind::CodeActions {
                path,
                version,
                range,
            } => match self.docs.get(&path) {
                None => return r.reply.fail(LspError::NotOpen(path)),
                Some(d) if d.version != version => return r.reply.fail(LspError::Stale),
                Some(d) => {
                    let a = d.index.text_pos_to_lsp(&d.text, range.start, self.encoding);
                    let b = d.index.text_pos_to_lsp(&d.text, range.end, self.encoding);
                    let (a, b) = ((a.line, a.character), (b.line, b.character));
                    // The server's diagnostics touching the range (Expert's quick fixes
                    // read them from the context).
                    let diagnostics: Vec<&lsp::Diagnostic> = self
                        .published
                        .get(&path)
                        .map(|ds| {
                            ds.iter()
                                .filter(|x| {
                                    let s = (x.range.start.line, x.range.start.character);
                                    let e = (x.range.end.line, x.range.end.character);
                                    s <= b && a <= e
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        "textDocument/codeAction".into(),
                        json!({
                            "textDocument": {"uri": uri::path_to_uri(&path)},
                            "range": {
                                "start": {"line": a.0, "character": a.1},
                                "end": {"line": b.0, "character": b.1}
                            },
                            "context": {"diagnostics": diagnostics, "triggerKind": 1}
                        }),
                        Some((path, version)),
                        Some(Kind::CodeActions),
                    )
                }
            },
            ReqKind::References {
                path,
                version,
                pos,
                include_declaration,
            } => match self.doc_params(&path, version, pos) {
                Ok(mut p) => {
                    p["context"] = json!({ "includeDeclaration": include_declaration });
                    (
                        "textDocument/references".into(),
                        p,
                        Some((path, version)),
                        Some(Kind::References),
                    )
                }
                Err(e) => return r.reply.fail(e),
            },
            ReqKind::Formatting {
                path,
                version,
                options,
            } => match self.docs.get(&path) {
                None => return r.reply.fail(LspError::NotOpen(path)),
                Some(d) if d.version != version => return r.reply.fail(LspError::Stale),
                Some(_) => (
                    "textDocument/formatting".into(),
                    json!({
                        "textDocument": {"uri": uri::path_to_uri(&path)},
                        "options": {
                            "tabSize": options.tab_size,
                            "insertSpaces": options.insert_spaces,
                            "trimTrailingWhitespace": true,
                            "insertFinalNewline": true,
                        }
                    }),
                    Some((path, version)),
                    Some(Kind::Formatting),
                ),
            },
            ReqKind::Definition { path, version, pos } => {
                match self.doc_params(&path, version, pos) {
                    Ok(p) => (
                        "textDocument/definition".into(),
                        p,
                        Some((path, version)),
                        Some(Kind::Definition),
                    ),
                    Err(e) => return r.reply.fail(e),
                }
            }
            ReqKind::Hover { path, version, pos } => match self.doc_params(&path, version, pos) {
                Ok(p) => (
                    "textDocument/hover".into(),
                    p,
                    Some((path, version)),
                    Some(Kind::Hover),
                ),
                Err(e) => return r.reply.fail(e),
            },
            ReqKind::Completion {
                path,
                version,
                pos,
                trigger,
            } => match self.doc_params(&path, version, pos) {
                Ok(mut p) => {
                    p["context"] = match trigger {
                        CompletionTrigger::Invoked => json!({"triggerKind": 1}),
                        CompletionTrigger::Character(c) => {
                            json!({"triggerKind": 2, "triggerCharacter": c.to_string()})
                        }
                        CompletionTrigger::Incomplete => json!({"triggerKind": 3}),
                    };
                    (
                        "textDocument/completion".into(),
                        p,
                        Some((path, version)),
                        Some(Kind::Completion),
                    )
                }
                Err(e) => return r.reply.fail(e),
            },
        };
        // A newer request of the same kind for the same document supersedes older ones.
        if let (Some(k), Some((path, _))) = (kind, &doc) {
            let old: Vec<i64> = self
                .pending
                .iter()
                .filter(|(_, p)| {
                    p.kind == Some(k) && p.doc.as_ref().is_some_and(|(dp, _)| dp == path)
                })
                .map(|(id, _)| *id)
                .collect();
            for id in old {
                self.cancel_id(id, LspError::Cancelled);
            }
        }
        let id = self.send_request(&method, params);
        self.pending.insert(
            id,
            PendingReq {
                ticket: r.ticket,
                doc,
                kind,
                reply: r.reply,
                deadline: Instant::now() + self.opts.request_timeout,
            },
        );
    }

    fn doc_params(
        &self,
        path: &PathBuf,
        version: i32,
        pos: TextPos,
    ) -> Result<serde_json::Value, LspError> {
        let doc = self
            .docs
            .get(path)
            .ok_or_else(|| LspError::NotOpen(path.clone()))?;
        if doc.version != version {
            return Err(LspError::Stale);
        }
        let p = doc.index.text_pos_to_lsp(&doc.text, pos, self.encoding);
        Ok(json!({
            "textDocument": {"uri": uri::path_to_uri(path)},
            "position": {"line": p.line, "character": p.character}
        }))
    }

    fn incoming(&mut self, env: Envelope) {
        match (env.method, env.id) {
            (Some(method), Some(id)) => self.server_request(&method, &id, env.params.as_deref()),
            (Some(method), None) => self.server_notification(&method, env.params.as_deref()),
            (None, Some(Id::Num(id))) => self.response(id, env.result.as_deref(), env.error),
            (None, _) => {}
        }
    }

    fn response(
        &mut self,
        id: i64,
        result: Option<&RawValue>,
        error: Option<transport::ResponseError>,
    ) {
        let phase_id = self.server.as_ref().map(|s| match s.phase {
            Phase::Initializing { id, .. } => (1, id),
            Phase::ShuttingDown { id, .. } => (2, id),
            _ => (0, -1),
        });
        match phase_id {
            Some((1, i)) if i == id => {
                if let Some(e) = error {
                    return self.give_up(crate::types::Failure::Initialize(format!(
                        "{} ({})",
                        e.message, e.code
                    )));
                }
                return self.on_initialized(result);
            }
            Some((2, i)) if i == id => {
                self.notify("exit", serde_json::Value::Null);
                if let Some(s) = &mut self.server {
                    s.phase = Phase::Exiting {
                        deadline: Instant::now() + SHUTDOWN_WAIT,
                    };
                }
                return;
            }
            _ => {}
        }
        if let Some(s) = &mut self.server {
            s.watch.answered();
        }
        // Unknown IDs are answers to requests already cancelled, timed out or stale.
        let Some(p) = self.pending.remove(&id) else {
            return;
        };
        if let Some((path, v)) = &p.doc
            && self.docs.get(path).map(|d| d.version) != Some(*v)
        {
            p.reply.fail(LspError::Stale);
            return self.wake();
        }
        if let Some(e) = error {
            let err = match e.code {
                -32800 => LspError::Cancelled,
                -32801 => LspError::Stale,
                code => LspError::Server {
                    code,
                    message: e.message,
                },
            };
            p.reply.fail(err);
            return self.wake();
        }
        let null = RawValue::NULL;
        let raw = result.unwrap_or(null);
        let doc_path = p.doc.as_ref().map(|(p, _)| p.clone()).unwrap_or_default();
        let what = p.kind.map_or("answer", Kind::name);
        let mut ctx = Ctx::new(self.encoding, &self.docs);
        let mut semantic = false;
        let mut resync: Option<String> = None;
        match p.reply {
            Reply::Definition(tx) => {
                let r = convert::definition(raw, &mut ctx);
                semantic = matches!(&r, Ok(v) if !v.is_empty());
                let _ = tx.send(r);
            }
            Reply::Hover(tx) => {
                let _ = tx.send(convert::hover(raw, &doc_path, &mut ctx));
            }
            Reply::Completion(tx) => {
                let _ = tx.send(convert::completion(raw, &doc_path, &mut ctx));
            }
            Reply::References(tx) => {
                // `Location[] | null`: the same shape as a definition's array form.
                let _ = tx.send(convert::definition(raw, &mut ctx));
            }
            Reply::Formatting(tx) => {
                let r = match self.docs.get(&doc_path) {
                    Some(d) => convert::formatting(raw, d, self.encoding),
                    None => Err(LspError::NotOpen(doc_path.clone())),
                };
                if let Err(LspError::OutOfSync(why)) = &r {
                    resync = Some(why.clone());
                }
                let _ = tx.send(r);
            }
            Reply::CodeActions(tx) => {
                let _ = tx.send(convert::code_actions(raw, &mut ctx));
            }
            Reply::Raw(tx) => {
                let _ = tx.send(
                    serde_json::from_str(raw.get()).map_err(|e| LspError::Decode(e.to_string())),
                );
            }
        }
        let dropped = std::mem::take(&mut ctx.dropped);
        self.log_dropped(what, dropped);
        if let Some(why) = resync {
            self.resync(&doc_path, &why);
        }
        self.wake();
        if semantic
            && let Some(s) = &mut self.server
            && !s.semantic_reported
        {
            s.semantic_reported = true;
            let since_spawn = s.spawned.elapsed();
            ide_perf::mark(ide_perf::Phase::ExpertReady);
            self.emit(Event::SemanticReady { since_spawn });
        }
    }

    fn server_request(&mut self, method: &str, id: &Id, params: Option<&RawValue>) {
        match method {
            "window/workDoneProgress/create"
            | "client/registerCapability"
            | "client/unregisterCapability" => self.respond(id, serde_json::Value::Null),
            "workspace/configuration" => {
                let n = params
                    .and_then(|p| serde_json::from_str::<lsp::ConfigurationParams>(p.get()).ok())
                    .map_or(1, |p| p.items.len());
                let v = self.opts.settings.clone().unwrap_or(serde_json::Value::Null);
                self.respond(id, serde_json::Value::Array(vec![v; n]));
            }
            "workspace/workspaceFolders" => {
                let name = self
                    .root
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.respond(id, json!([{"uri": self.root_uri, "name": name}]));
            }
            "window/showMessageRequest" => {
                if let Some(p) = params
                    .and_then(|p| serde_json::from_str::<lsp::ShowMessageRequestParams>(p.get()).ok())
                {
                    self.emit(Event::Message {
                        level: level(p.typ),
                        text: p.message,
                    });
                }
                self.respond(id, serde_json::Value::Null);
            }
            "workspace/applyEdit" => self.respond(
                id,
                json!({"applied": false, "failureReason": "Iridis does not apply server edits yet"}),
            ),
            _ => self.write(&json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": format!("{method} is not supported by Iridis")}
            })),
        }
    }

    fn server_notification(&mut self, method: &str, params: Option<&RawValue>) {
        let Some(params) = params else { return };
        match method {
            "textDocument/publishDiagnostics" => {
                let received = Instant::now();
                // Each diagnostic decoded on its own: one malformed item must not drop the
                // whole set and leave the file's previous diagnostics showing (EXP-05).
                #[derive(serde::Deserialize)]
                struct Publish {
                    uri: String,
                    #[serde(default)]
                    version: Option<i32>,
                    #[serde(default)]
                    diagnostics: Vec<Box<RawValue>>,
                }
                let p = match serde_json::from_str::<Publish>(params.get()) {
                    Ok(p) => p,
                    Err(e) => {
                        return self.log(
                            MessageLevel::Warning,
                            format!("publishDiagnostics ignored: {e}"),
                        );
                    }
                };
                let mut dropped = Vec::new();
                let diagnostics: Vec<lsp::Diagnostic> =
                    convert::lenient(p.diagnostics, "diagnostic", &mut dropped);
                self.log_dropped("publishDiagnostics", dropped);
                let p = lsp::PublishDiagnosticsParams {
                    uri: match p.uri.parse() {
                        Ok(u) => u,
                        Err(_) => return,
                    },
                    version: p.version,
                    diagnostics,
                };
                let Some(path) = uri::uri_to_path(p.uri.as_str()) else {
                    return;
                };
                let doc_version = self.docs.get(&path).map(|d| d.version);
                if let (Some(sv), Some(dv)) = (p.version, doc_version)
                    && sv < dv
                {
                    return; // older than the document: discard (spec LS-03)
                }
                self.published.insert(path.clone(), p.diagnostics.clone());
                let mut ctx = Ctx::new(self.encoding, &self.docs);
                let diagnostics = convert::diagnostics(&path, p.diagnostics, &mut ctx);
                self.emit(Event::Diagnostics(FileDiagnostics {
                    path,
                    server_version: p.version,
                    doc_version,
                    diagnostics,
                    received,
                }));
            }
            "$/progress" => {
                let Ok(p) = serde_json::from_str::<lsp::ProgressParams>(params.get()) else {
                    return;
                };
                let token = match p.token {
                    lsp::NumberOrString::Number(n) => n.to_string(),
                    lsp::NumberOrString::String(s) => s,
                };
                let lsp::ProgressParamsValue::WorkDone(w) = p.value;
                let now = Instant::now();
                if let Some(s) = &mut self.server {
                    if let Some(h) = &mut s.engine {
                        h.moved = now;
                    }
                    match &w {
                        lsp::WorkDoneProgress::Begin(b) => {
                            s.watch.progress_begin(&token, &b.title, now)
                        }
                        lsp::WorkDoneProgress::Report(_) => s.watch.progress_report(&token, now),
                        lsp::WorkDoneProgress::End(_) => s.watch.progress_end(&token),
                    }
                }
                let ev = match w {
                    lsp::WorkDoneProgress::Begin(b) => {
                        if crate::engine::started(&b.title) {
                            self.engine_start_began(now);
                        }
                        self.progress.insert(token.clone(), b.title.clone());
                        Progress {
                            token,
                            title: b.title,
                            message: b.message,
                            percentage: b.percentage,
                            done: false,
                        }
                    }
                    lsp::WorkDoneProgress::Report(r) => Progress {
                        title: self.progress.get(&token).cloned().unwrap_or_default(),
                        token,
                        message: r.message,
                        percentage: r.percentage,
                        done: false,
                    },
                    lsp::WorkDoneProgress::End(e) => Progress {
                        title: {
                            let title = self.progress.remove(&token).unwrap_or_default();
                            if crate::engine::started(&title) {
                                self.engine_start_ended(now);
                            }
                            title
                        },
                        token,
                        message: e.message,
                        percentage: None,
                        done: true,
                    },
                };
                self.emit(Event::Progress(ev));
            }
            "window/logMessage" => {
                if let Ok(p) = serde_json::from_str::<lsp::LogMessageParams>(params.get()) {
                    self.check_engine_failure(&p.message);
                    self.emit(Event::Log {
                        level: level(p.typ),
                        text: p.message,
                    });
                }
            }
            "window/showMessage" => {
                if let Ok(p) = serde_json::from_str::<lsp::ShowMessageParams>(params.get()) {
                    self.check_engine_failure(&p.message);
                    self.emit(Event::Message {
                        level: level(p.typ),
                        text: p.message,
                    });
                }
            }
            _ => {}
        }
    }
}

fn level(t: lsp::MessageType) -> MessageLevel {
    match t {
        lsp::MessageType::ERROR => MessageLevel::Error,
        lsp::MessageType::WARNING => MessageLevel::Warning,
        lsp::MessageType::INFO => MessageLevel::Info,
        _ => MessageLevel::Log,
    }
}

fn language_id(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("heex") => "phoenix-heex",
        Some("eex") => "eex",
        Some("leex") => "eex",
        _ => "elixir",
    }
}

fn did_open(path: &std::path::Path, d: &Doc) -> serde_json::Value {
    json!({"textDocument": {
        "uri": uri::path_to_uri(path),
        "languageId": language_id(path),
        "version": d.version,
        "text": d.text
    }})
}

fn spawn_writer(mut stdin: Box<dyn Write + Send>) -> Sender<Vec<u8>> {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let _ = std::thread::Builder::new()
        .name("iridis-lsp-write".into())
        .spawn(move || {
            for frame in rx {
                if stdin.write_all(&frame).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
    tx
}

fn spawn_reader(stdout: Box<dyn Read + Send>, generation: u64, inbox: Sender<Msg>) {
    let _ = std::thread::Builder::new()
        .name("iridis-lsp-read".into())
        .spawn(move || {
            let mut r = BufReader::with_capacity(64 * 1024, stdout);
            let mut buf = Vec::new();
            let error = loop {
                match transport::read_message(&mut r, &mut buf) {
                    Ok(true) => match Envelope::parse(&buf) {
                        Ok(env) => {
                            if inbox.send(Msg::Incoming { generation, env }).is_err() {
                                return;
                            }
                        }
                        Err(_) => continue, // not JSON-RPC: skip the message
                    },
                    Ok(false) => break None,
                    Err(e) => break Some(e.to_string()),
                }
            };
            let _ = inbox.send(Msg::Closed { generation, error });
        });
}

fn spawn_stderr(mut stderr: Box<dyn Read + Send>, tail: Arc<Mutex<Vec<u8>>>) {
    let _ = std::thread::Builder::new()
        .name("iridis-lsp-stderr".into())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut t) = tail.lock() {
                            t.extend_from_slice(&buf[..n]);
                            if t.len() > STDERR_TAIL {
                                let cut = t.len() - STDERR_TAIL;
                                t.drain(..cut);
                            }
                        }
                    }
                }
            }
        });
}
