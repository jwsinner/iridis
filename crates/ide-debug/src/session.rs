//! The debug session: one worker that owns the model, one that waits for answers
//! (ADR 0532). Nothing here runs on, or blocks, the caller's thread.
//!
//! ```text
//!  UI thread ── Command (try_send, fails fast) ─┐
//!  channel reader ── Wake (after each DEBUG event in the lane) ─┐
//!                                               ▼               ▼
//!                       iridis-debug: drains the lane, decodes events (bounded), applies
//!                       commands and answers, sends requests, publishes a snapshot
//!                       (one pointer swap) and calls `notify`
//!                                    │ PendingReply                ▲ Reply (decoded)
//!                                    ▼                             │
//!                       iridis-debug-wait: waits for answers in order, decodes them
//! ```
//!
//! The UI reads [`DebugSession::snapshot`] (lock-free) when `notify` fires.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use ide_runtime::helper::source::{self, Difference, SourceLink};
use ide_runtime::helper::{
    CAP_DEBUG, CAP_SOURCE, DebugLane, DebugReply, PendingReply, RuntimeClient, RuntimeError,
    RuntimeSession, SourceInfo,
};

use crate::decode::{self, Limits};
use ide_runtime::helper::PathStep;

use crate::model::{
    Answer, BeamCommand, Command, CommandError, DebugSnapshot, EvalId, Kind, Model, ProcessHandle,
    Reply, Request, SourceCheck, ValueToken, WatchId,
};
use crate::wire::{self, BeamOptions, BreakpointOptions, Scope, StepKind, ValueTarget, method};

/// Commands and answers the worker's input queue holds; a full queue fails commands with
/// [`CommandError::Busy`].
const INPUT_QUEUE: usize = 1024;
/// Inputs applied before the worker publishes (a burst is coalesced into one snapshot).
const BATCH: usize = 256;
/// While a request waits for a free slot on the connection, the worker looks again this
/// often.
const RETRY: Duration = Duration::from_millis(5);
/// How long the worker waits for the engine's detach when the session is dropped.
const DETACH_WAIT: Duration = Duration::from_secs(2);

/// Options of a [`DebugSession`].
#[derive(Clone, Debug, Default)]
pub struct SessionConfig {
    /// Decoding bounds.
    pub limits: Limits,
    /// The project root, for the E-04 source check (origin of the compiled path), and the
    /// code a step into may enter (code compiled from under it, outside `deps/` and
    /// `_build/`; the VM's working directory when `None`).
    pub project_root: Option<PathBuf>,
    /// Dependency packages (application names, `phoenix`, `ecto`) a step into may
    /// instrument and enter besides project code (DBG-04; default none).
    pub step_packages: Vec<Box<str>>,
    /// The project's trust (G9; ADR 0573). Evaluation, watches, conditions and log points
    /// run only while it is valid; `None` (or a revoked grant) keeps them off in the engine.
    pub trust: Option<ide_mix::TrustedProject>,
}

enum Input {
    Wake,
    Cmd(Command),
    /// The connection, its DEBUG lane, and whether it is a debug test run's.
    Bind(Box<(RuntimeClient, DebugLane, bool)>),
    Reply(Reply),
    Shutdown,
}

enum Waiting {
    Debug {
        link: u32,
        kind: Kind,
        method: u16,
        pending: PendingReply<DebugReply>,
    },
    Source {
        link: u32,
        kind: Kind,
        files: Vec<PathBuf>,
        pending: PendingReply<SourceInfo>,
    },
}

/// A debug session for one runtime run (ADR 0532): the breakpoint store, the paused
/// processes, and the connection to the VM's debug engine, re-armed on every
/// [`bind`](Self::bind).
///
/// Every method returns at once. Their effects show in the next [`snapshot`](Self::snapshot);
/// `notify` (given to [`start`](Self::start)) runs on a worker after each publish, to ask
/// the UI for a redraw. Dropping the session detaches the engine (every paused process is
/// resumed) and stops the workers.
pub struct DebugSession {
    tx: SyncSender<Input>,
    published: Arc<ArcSwap<DebugSnapshot>>,
    worker: Option<JoinHandle<()>>,
    /// Host ids of evaluations, watches and VALUE requests.
    next_id: AtomicU64,
}

impl std::fmt::Debug for DebugSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self.published.load();
        f.debug_struct("DebugSession")
            .field("version", &s.version)
            .field("link", &s.link)
            .field("state", &s.state)
            .finish_non_exhaustive()
    }
}

impl DebugSession {
    /// Starts the workers, unbound (breakpoints set now are armed at the first bind).
    pub fn start(
        config: SessionConfig,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<DebugSession> {
        let (tx, rx) = mpsc::sync_channel(INPUT_QUEUE);
        let (wtx, wrx) = mpsc::sync_channel(crate::model::MAX_IN_FLIGHT * 4);
        let mut model = Model::new(config.limits);
        model.set_step_options(config.project_root.as_deref(), config.step_packages.clone());
        model.set_trust(config.trust.clone());
        let first = model.snapshot().expect("a new model has a first snapshot");
        let published = Arc::new(ArcSwap::from_pointee(first));
        let limits = config.limits;
        let root = config.project_root.clone().unwrap_or_default();
        let reply_tx = tx.clone();
        thread::Builder::new()
            .name("iridis-debug-wait".into())
            .spawn(move || waiter(wrx, reply_tx, limits, root))?;
        let w = Worker {
            model,
            rx,
            tx: tx.clone(),
            waiter: wtx,
            client: None,
            lane: None,
            published: published.clone(),
            notify: Box::new(notify),
            retry: false,
        };
        let worker = thread::Builder::new()
            .name("iridis-debug".into())
            .spawn(move || w.run())?;
        Ok(DebugSession {
            tx,
            published,
            worker: Some(worker),
            next_id: AtomicU64::new(1),
        })
    }

    /// The latest snapshot (lock-free; never waits).
    pub fn snapshot(&self) -> Arc<DebugSnapshot> {
        self.published.load_full()
    }

    fn send(&self, i: Input) -> Result<(), CommandError> {
        match self.tx.try_send(i) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(CommandError::Busy),
            Err(TrySendError::Disconnected(_)) => Err(CommandError::Ended),
        }
    }

    /// Binds a connection (the first, or a new one after the previous ended): the link
    /// goes up by one, handles of the old link become stale, and every stored breakpoint is
    /// sent again; [`Breakpoint::rearm`](crate::model::Breakpoint::rearm) compares each new
    /// resolution with the previous one.
    pub fn bind(&self, client: RuntimeClient, lane: DebugLane) -> Result<(), CommandError> {
        self.send(Input::Bind(Box::new((client, lane, false))))
    }

    /// [`bind`](Self::bind) the connection of a debug test run (DBG-08, ADR 0611): the VM
    /// is booting, so every breakpoint goes by name and waits in the engine until its
    /// module exists (a project module once Mix has put it on the code path, a test module
    /// once the run compiles it), and TEST_READY follows them. The run's first test starts
    /// once the engine has them all armed.
    pub fn bind_test_run(
        &self,
        client: RuntimeClient,
        lane: DebugLane,
    ) -> Result<(), CommandError> {
        self.send(Input::Bind(Box::new((client, lane, true))))
    }

    /// [`bind`](Self::bind) to an attached [`RuntimeSession`] (takes its DEBUG lane).
    pub fn bind_session(&self, s: &mut RuntimeSession) -> Result<(), CommandError> {
        let client = s.client().clone();
        let lane = s.take_debug_lane().ok_or(CommandError::NotConnected)?;
        self.bind(client, lane)
    }

    /// [`bind_test_run`](Self::bind_test_run) to an attached [`RuntimeSession`].
    pub fn bind_test_run_session(&self, s: &mut RuntimeSession) -> Result<(), CommandError> {
        let client = s.client().clone();
        let lane = s.take_debug_lane().ok_or(CommandError::NotConnected)?;
        self.bind_test_run(client, lane)
    }

    /// Sends a command to the worker.
    pub fn command(&self, c: Command) -> Result<(), CommandError> {
        self.send(Input::Cmd(c))
    }

    /// Sets (or re-scopes) the breakpoint at `file`:`line` of `module`
    /// ([`crate::locate::module_at_line`]).
    pub fn set_breakpoint(
        &self,
        file: impl Into<PathBuf>,
        line: u32,
        module: &str,
        scope: Scope,
    ) -> Result<(), CommandError> {
        self.command(Command::SetBreakpoint {
            file: file.into(),
            line,
            module: module.into(),
            scope,
        })
    }

    /// [`set_breakpoint`](Self::set_breakpoint) with options (DBG-05): a condition, a hit
    /// count, a log message. A condition or a log message needs a trusted project
    /// ([`SessionConfig::trust`]); a condition that fails stops the process with the error
    /// ([`PausedWire::condition_error`](crate::decode::PausedWire::condition_error)), and
    /// the breakpoint's [`report`](crate::model::Breakpoint::report) counts it.
    pub fn set_breakpoint_with(
        &self,
        file: impl Into<PathBuf>,
        line: u32,
        module: &str,
        scope: Scope,
        options: BreakpointOptions,
    ) -> Result<(), CommandError> {
        self.command(Command::SetBreakpointWith {
            file: file.into(),
            line,
            module: module.into(),
            scope,
            options: Some(options),
        })
    }

    /// Changes the options of the breakpoint at `file`:`line`.
    pub fn set_breakpoint_options(
        &self,
        file: &Path,
        line: u32,
        options: BreakpointOptions,
    ) -> Result<(), CommandError> {
        self.command(Command::BreakpointOptions {
            file: file.to_path_buf(),
            line,
            options,
        })
    }

    fn id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Evaluates `expr` (Elixir) in frame `frame` (`None`: top) of a paused process, in a
    /// separate short-lived process with the frame's variables and the module's aliases,
    /// imports and requires at that line (DBG-05; ADRs 0570, 0571). The paused process
    /// runs nothing. The answer is the paused entry's [`eval`](crate::model::Paused::eval)
    /// with the returned id. Trusted projects only.
    pub fn evaluate(
        &self,
        h: ProcessHandle,
        frame: Option<u32>,
        expr: &str,
    ) -> Result<EvalId, CommandError> {
        self.check(h)?;
        let id = EvalId(self.id());
        self.command(Command::Evaluate {
            handle: h,
            frame,
            expr: expr.into(),
            id,
        })?;
        Ok(id)
    }

    /// Adds a watch expression: evaluated in the top frame of each paused process now and
    /// at every stop ([`Paused::watch`](crate::model::Paused::watch)).
    pub fn add_watch(&self, expr: &str) -> Result<WatchId, CommandError> {
        let id = WatchId(self.id());
        self.command(Command::AddWatch {
            id,
            expr: expr.into(),
        })?;
        Ok(id)
    }

    /// Removes a watch.
    pub fn remove_watch(&self, id: WatchId) -> Result<(), CommandError> {
        self.command(Command::RemoveWatch(id))
    }

    /// The project's trust changed (G9; ADR 0573): a grant turns evaluation, watches,
    /// conditions and log points on (in an attached engine at once), `None` turns them off.
    /// [`SessionConfig::trust`] is the trust at start.
    pub fn set_trust(&self, trust: Option<ide_mix::TrustedProject>) -> Result<(), CommandError> {
        self.command(Command::SetTrust(trust))
    }

    /// Asks for a variable or an evaluation result as a bounded, masked
    /// [`TermPart`](ide_runtime::helper::TermPart): the whole value (`path` empty,
    /// `offset` 0: a [`TermView`](ide_runtime::helper::inspect::TermView)'s base) or the
    /// part a view's [`FetchRequest`](ide_runtime::helper::inspect::FetchRequest) asks for
    /// (its `path` and `offset`). The answer is the paused entry's
    /// [`value`](crate::model::Paused::value) with the returned token.
    pub fn fetch_value(
        &self,
        h: ProcessHandle,
        target: ValueTarget,
        path: Vec<PathStep>,
        offset: u64,
    ) -> Result<ValueToken, CommandError> {
        self.check(h)?;
        let token = ValueToken(self.id());
        self.command(Command::Value {
            handle: h,
            target,
            path,
            offset,
            token,
        })?;
        Ok(token)
    }

    /// Removes the breakpoint at `file`:`line`.
    pub fn clear_breakpoint(&self, file: &Path, line: u32) -> Result<(), CommandError> {
        self.command(Command::ClearBreakpoint {
            file: file.to_path_buf(),
            line,
        })
    }

    fn check(&self, h: ProcessHandle) -> Result<(), CommandError> {
        let current = self.published.load().link;
        if h.link != current {
            return Err(CommandError::Stale {
                handle: h.link,
                current,
            });
        }
        Ok(())
    }

    /// Resumes a paused process.
    pub fn resume(&self, h: ProcessHandle) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Continue(h))
    }

    /// Steps a paused process over its line: it stops at the next line of the current
    /// function, or of the caller it returns to; deeper calls (recursion included) run on
    /// (DBG-04). Every other process keeps running. The snapshot's `stepping` table lists
    /// it until it stops again.
    pub fn step_over(&self, h: ProcessHandle) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Step(h, StepKind::Over))
    }

    /// Steps a paused process into its line's call: project code is instrumented on the
    /// way, dependencies only for [`set_step_packages`](Self::set_step_packages). A
    /// GenServer call to a project GenServer, or a fun an Agent or a Task runs, is followed
    /// into that process, which stops (the stepping process's
    /// [`Stepping::continued_in`](crate::model::Stepping::continued_in) names it), while
    /// this one stops at its own next line. Without a call to enter it is a step over.
    pub fn step_into(&self, h: ProcessHandle) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Step(h, StepKind::Into))
    }

    /// Steps a paused process out: it stops at the next line of the caller it returns to.
    pub fn step_out(&self, h: ProcessHandle) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Step(h, StepKind::Out))
    }

    /// Resumes a paused process until it reaches `file`:`line` (run to cursor), at any
    /// depth; a breakpoint on the way stops it first. The module is read from the file on
    /// the session's worker; [`run_to_module`](Self::run_to_module) when the caller knows
    /// it. A line that cannot be stopped at leaves the process paused and sets
    /// [`last_error`](DebugSnapshot::last_error).
    pub fn run_to(&self, h: ProcessHandle, file: &Path, line: u32) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::RunTo {
            handle: h,
            file: file.to_path_buf(),
            line,
            module: None,
        })
    }

    /// [`run_to`](Self::run_to) in a known module
    /// ([`crate::locate::module_at_line`]).
    pub fn run_to_module(
        &self,
        h: ProcessHandle,
        file: &Path,
        line: u32,
        module: &str,
    ) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::RunTo {
            handle: h,
            file: file.to_path_buf(),
            line,
            module: Some(module.into()),
        })
    }

    /// Dependency packages (application names) a step into may instrument and enter,
    /// besides project code; kept for later attaches.
    pub fn set_step_packages(&self, packages: Vec<Box<str>>) -> Result<(), CommandError> {
        self.command(Command::StepPackages(packages))
    }

    /// Asks for a paused process's frames, with the variables of `frame` (`None`: top).
    pub fn frames(&self, h: ProcessHandle, frame: Option<u32>) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Frames(h, frame))
    }

    /// Re-reads the paused set and the breakpoints from the engine.
    pub fn refresh(&self) -> Result<(), CommandError> {
        self.command(Command::Refresh)
    }

    /// The IDE compiled `modules` (`None`: re-check every breakpoint module).
    pub fn modules_changed(&self, modules: Option<Vec<Box<str>>>) -> Result<(), CommandError> {
        self.command(Command::ModulesChanged(modules))
    }

    /// Detaches the engine (everyone resumes; modules are restored). The store is kept.
    pub fn detach(&self) -> Result<(), CommandError> {
        self.command(Command::Detach)
    }

    /// Attaches again on the same connection after [`detach`](Self::detach).
    pub fn attach(&self) -> Result<(), CommandError> {
        self.command(Command::Attach)
    }

    // -----------------------------------------------------------------------------------
    // BEAM-only (DBG-07); each needs its feature ([`crate::features::Feature`]).

    /// Asks for a page of a paused process's mailbox (`limit` ≤ 500), with its links and
    /// monitors; the answer shows in [`BeamState::mailbox`](crate::model::BeamState::mailbox).
    pub fn mailbox(&self, h: ProcessHandle, offset: u32, limit: u32) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Beam(BeamCommand::Mailbox {
            handle: h,
            offset,
            limit,
        }))
    }

    /// Asks for the processes waiting in `GenServer.call` on these paused ones (≤ 64), with
    /// the time each has waited against its timeout.
    pub fn callers(&self, hs: Vec<ProcessHandle>) -> Result<(), CommandError> {
        if let Some(h) = hs.first() {
            self.check(*h)?;
        }
        self.command(Command::Beam(BeamCommand::Callers(hs)))
    }

    /// Holds (suspends) a paused process's callers, so their calls do not time out while it
    /// is paused, or releases them; held callers are released when it resumes.
    pub fn hold_callers(&self, h: ProcessHandle, hold: bool) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Beam(BeamCommand::HoldCallers(h, hold)))
    }

    /// Break on raise, raise notices and crash events; kept for later attaches.
    pub fn set_beam_options(&self, o: BeamOptions) -> Result<(), CommandError> {
        self.command(Command::Beam(BeamCommand::Options(o)))
    }

    /// Records the call history of these processes (≤ 16 at once; a ring of 1,000 events
    /// each, isolated from the user's `:dbg`).
    pub fn history_start(&self, hs: Vec<ProcessHandle>) -> Result<(), CommandError> {
        if let Some(h) = hs.first() {
            self.check(*h)?;
        }
        self.command(Command::Beam(BeamCommand::HistoryStart(hs)))
    }

    /// Stops recording these processes (`None`: all).
    pub fn history_stop(&self, hs: Option<Vec<ProcessHandle>>) -> Result<(), CommandError> {
        self.command(Command::Beam(BeamCommand::HistoryStop(hs)))
    }

    /// Asks for a page of a process's history: up to `limit` events before the sequence
    /// number `before` (`None`: the latest).
    pub fn history(
        &self,
        h: ProcessHandle,
        before: Option<u64>,
        limit: u32,
    ) -> Result<(), CommandError> {
        self.check(h)?;
        self.command(Command::Beam(BeamCommand::History {
            handle: h,
            before,
            limit,
        }))
    }

    /// Removes a notice (`None`: all).
    pub fn dismiss_notice(&self, id: Option<u64>) -> Result<(), CommandError> {
        self.command(Command::Beam(BeamCommand::Dismiss(id)))
    }
}

impl Drop for DebugSession {
    fn drop(&mut self) {
        // The worker never blocks for long, so this returns promptly even with a full queue.
        let _ = self.tx.send(Input::Shutdown);
        // Not joined: the worker's detach may wait for the VM (≤ 2 s).
        drop(self.worker.take());
    }
}

// ---------------------------------------------------------------------------------------
// The model's worker

struct Worker {
    model: Model,
    rx: Receiver<Input>,
    tx: SyncSender<Input>,
    waiter: SyncSender<Waiting>,
    client: Option<RuntimeClient>,
    lane: Option<DebugLane>,
    published: Arc<ArcSwap<DebugSnapshot>>,
    notify: Box<dyn Fn() + Send + Sync>,
    /// A request waits for a slot on the connection.
    retry: bool,
}

fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

impl Worker {
    fn run(mut self) {
        'outer: loop {
            let first = if self.retry {
                match self.rx.recv_timeout(RETRY) {
                    Ok(i) => Some(i),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match self.rx.recv() {
                    Ok(i) => Some(i),
                    Err(_) => break,
                }
            };
            if let Some(i) = first
                && !self.handle(i)
            {
                break;
            }
            // Stops first: they are what the user waits for.
            self.drain_lane();
            for _ in 0..BATCH {
                match self.rx.try_recv() {
                    Ok(i) => {
                        if !self.handle(i) {
                            break 'outer;
                        }
                    }
                    Err(_) => break,
                }
            }
            self.drain_lane();
            // A revoked trust turns evaluation off before anything else is sent.
            self.model.check_trust();
            self.publish();
            self.pump();
            // Errors of requests that could not be sent show at once.
            self.publish();
        }
        self.shutdown();
    }

    /// Returns false on shutdown.
    fn handle(&mut self, i: Input) -> bool {
        match i {
            Input::Wake => {}
            Input::Cmd(c) => {
                let _ = self.model.command(resolve_module(c));
            }
            Input::Reply(r) => self.model.reply(r),
            Input::Bind(b) => {
                let (client, lane, test_run) = *b;
                let tx = self.tx.clone();
                lane.set_notify(move || {
                    // A full queue already holds inputs, each followed by a lane drain.
                    let _ = tx.try_send(Input::Wake);
                });
                let caps = client.capabilities();
                self.client = Some(client);
                self.lane = Some(lane);
                self.model
                    .bind(caps & CAP_DEBUG != 0, caps & CAP_SOURCE != 0, test_run);
            }
            Input::Shutdown => return false,
        }
        true
    }

    fn drain_lane(&mut self) {
        let link = self.model.link();
        loop {
            let Some(lane) = &mut self.lane else { return };
            match lane.try_recv() {
                Ok(Some(e)) => {
                    let popped = now_ns();
                    self.model.event(link, e.method, e.seq, &e.payload, popped);
                }
                Ok(None) => return,
                Err(e) => {
                    let mut why = String::new();
                    let _ = std::fmt::Write::write_fmt(&mut why, format_args!("{e}"));
                    self.model.lost(link, &why);
                    self.lane = None;
                    return;
                }
            }
        }
    }

    fn publish(&mut self) {
        if let Some(s) = self.model.snapshot() {
            self.published.store(Arc::new(s));
            (self.notify)();
        }
    }

    /// Sends queued requests while the in-flight bound and the connection allow.
    fn pump(&mut self) {
        self.retry = false;
        while let Some(req) = self.model.next_request() {
            let Some(client) = &self.client else {
                self.model.reply(failed(&req, CommandError::NotConnected));
                continue;
            };
            let sent = match &req.source_module {
                Some(m) => client.source(&[&**m], &[]).map(|pending| {
                    let files = match req.kind {
                        Kind::Source(id) => self.model.files_of(id),
                        _ => Vec::new(),
                    };
                    Waiting::Source {
                        link: req.link,
                        kind: req.kind,
                        files,
                        pending,
                    }
                }),
                None => client
                    .debug_call(req.method, &req.payload, req.timeout)
                    .map(|pending| Waiting::Debug {
                        link: req.link,
                        kind: req.kind,
                        method: req.method,
                        pending,
                    }),
            };
            match sent {
                Ok(w) => {
                    if let Err(e) = self.waiter.try_send(w) {
                        // The waiter's queue is sized above the in-flight bound.
                        let w = match e {
                            TrySendError::Full(w) | TrySendError::Disconnected(w) => w,
                        };
                        drop(w);
                        self.model.reply(failed(&req, CommandError::Ended));
                    }
                }
                Err(RuntimeError::Busy) => {
                    // The connection's own limit is shared with the runtime views.
                    self.model.requeue(req);
                    self.retry = true;
                    return;
                }
                Err(e) => {
                    let err = command_error(req.method, e, self.model.limits());
                    self.model.reply(failed(&req, err));
                }
            }
        }
    }

    fn shutdown(mut self) {
        let Some(req) = self.model.shutdown_request() else {
            return;
        };
        if let Some(client) = &self.client
            && let Ok(p) = client.debug_call(req.method, &req.payload, DETACH_WAIT)
        {
            let _ = p.wait();
        }
        self.lane = None;
    }
}

/// RUN_TO without a module: the innermost module of the file at that line, from the file
/// on disk (parsed here, on the worker; the caller that has the editor's buffer passes it).
fn resolve_module(c: Command) -> Command {
    match c {
        Command::RunTo {
            handle,
            file,
            line,
            module: None,
        } => {
            let module = std::fs::read_to_string(&file).ok().and_then(|text| {
                let parsed = ide_index::ParsedFile::new(text);
                crate::locate::module_at_line(parsed.text().as_bytes(), parsed.symbols(), line)
                    .map(Box::<str>::from)
            });
            Command::RunTo {
                handle,
                file,
                line,
                module,
            }
        }
        other => other,
    }
}

fn failed(req: &Request, e: CommandError) -> Reply {
    Reply {
        link: req.link,
        kind: req.kind,
        seq: 0,
        result: Err(e),
    }
}

/// A runtime error as the UI shows it.
fn command_error(method: u16, e: RuntimeError, lim: &Limits) -> CommandError {
    let fail = |code: Option<u16>, m: String| CommandError::Failed {
        method,
        code,
        message: m.into(),
    };
    match e {
        RuntimeError::Remote(r) if r.code.0 == wire::code::NOT_PAUSED => CommandError::NotPaused,
        RuntimeError::Remote(r) if r.code.0 == wire::code::DEBUGGER_BUSY => {
            let mut m = r.message;
            if let Some((node, id, serial, _)) = decode::busy_holder(&r.detail, lim) {
                let _ = std::fmt::Write::write_fmt(
                    &mut m,
                    format_args!(" (held by <{id}.{serial}> on {node})"),
                );
            }
            fail(Some(r.code.0), m)
        }
        RuntimeError::Remote(r) => fail(Some(r.code.0), r.message),
        RuntimeError::NotFound(m) => fail(Some(wire::code::NOT_FOUND), m),
        RuntimeError::NotLocal(m) => fail(Some(wire::code::NOT_LOCAL), m),
        RuntimeError::BadRequest(m) => fail(Some(wire::code::BAD_REQUEST), m),
        RuntimeError::Timeout(m) => fail(Some(7), m),
        RuntimeError::Busy => CommandError::Busy,
        RuntimeError::TargetDown(_) | RuntimeError::Channel(_) => CommandError::NotConnected,
        other => {
            let mut m = String::new();
            let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{other}"));
            fail(None, m)
        }
    }
}

// ---------------------------------------------------------------------------------------
// The answers' worker

fn waiter(rx: Receiver<Waiting>, tx: SyncSender<Input>, lim: Limits, root: PathBuf) {
    while let Ok(w) = rx.recv() {
        let reply = match w {
            Waiting::Debug {
                link,
                kind,
                method,
                pending,
            } => {
                let (seq, result) = match pending.wait() {
                    Ok(r) => (r.seq, answer(kind, &r.payload, &lim)),
                    Err(e) => (0, Err(command_error(method, e, &lim))),
                };
                Reply {
                    link,
                    kind,
                    seq,
                    result,
                }
            }
            Waiting::Source {
                link,
                kind,
                files,
                pending,
            } => {
                let result = match pending.wait() {
                    Ok(info) => Ok(Answer::Source(source_check(&info, &files, &root))),
                    Err(e) => Err(command_error(method::DEBUG_INFO, e, &lim)),
                };
                Reply {
                    link,
                    kind,
                    seq: 0,
                    result,
                }
            }
        };
        if tx.send(Input::Reply(reply)).is_err() {
            return;
        }
    }
}

fn answer(kind: Kind, payload: &[u8], lim: &Limits) -> Result<Answer, CommandError> {
    let r = match kind {
        Kind::Attach => decode::info(payload, lim).map(Answer::Info),
        Kind::SetBp(_) => decode::breakpoint(payload, lim).map(Answer::Breakpoint),
        Kind::ClearBp => decode::cleared(payload, lim).map(|_| Answer::Cleared),
        Kind::Continue(_) => decode::pid_msg(payload, lim).map(|_| Answer::Continued),
        Kind::Step(_) | Kind::RunTo(_) => decode::step(payload, lim).map(Answer::Step),
        Kind::StepOptions | Kind::TestReady => Ok(Answer::Empty),
        Kind::Frames(_) => decode::frames(payload, lim).map(Answer::Frames),
        Kind::Paused => decode::paused_list(payload, lim).map(Answer::Paused),
        Kind::List => decode::breakpoint_list(payload, lim).map(Answer::List),
        Kind::Detach => decode::detached(payload, lim).map(|d| Answer::Detached(d.left)),
        Kind::ModulesChanged | Kind::Source(_) => Ok(Answer::Empty),
        Kind::Evaluate(..) | Kind::Watches(..) => {
            decode::evaluated(payload, lim).map(Answer::Evaluated)
        }
        Kind::Value(..) => decode::value(payload, lim).map(Answer::Value),
        Kind::Options => decode::options(payload, lim).map(Answer::Options),
        Kind::Beam(k) => crate::model::beam::decode_answer(k, payload, lim).map(Answer::Beam),
    };
    r.map_err(|e| {
        let mut m = String::new();
        let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{e}"));
        CommandError::Failed {
            method: 0,
            code: None,
            message: m.into(),
        }
    })
}

/// The E-04 check: is the module compiled from the breakpoint's file?
fn source_check(info: &SourceInfo, files: &[PathBuf], root: &Path) -> SourceCheck {
    let Some(m) = info.modules.first() else {
        return SourceCheck::Unknown;
    };
    let Some(link): Option<SourceLink> = source::link(m, None, root, &()) else {
        return SourceCheck::Unknown;
    };
    let same = |a: &Path, b: &Path| {
        a == b
            || match (a.canonicalize(), b.canonicalize()) {
                (Ok(x), Ok(y)) => x == y,
                _ => false,
            }
    };
    if files.is_empty() || files.iter().any(|f| same(f, &link.path)) {
        // Asked once a breakpoint is armed, i.e. the module runs instrumented code, which
        // SOURCE (code:module_status/1) cannot tell from older code. Real staleness is the
        // engine's to report (`stale_beam`, MODULES_CHANGED; ADR 0523).
        let mut d = link.differences;
        d.retain(|x| *x != Difference::VmRunsOlderCode);
        SourceCheck::Matches(d)
    } else {
        SourceCheck::OtherFile(link.path)
    }
}

/// Blocks until `pred` holds for a snapshot or `timeout` passes; for tests and background
/// threads, never the UI thread. Returns the last snapshot seen.
pub fn wait_for(
    s: &DebugSession,
    timeout: Duration,
    pred: impl Fn(&DebugSnapshot) -> bool,
) -> Result<Arc<DebugSnapshot>, Arc<DebugSnapshot>> {
    let deadline = Instant::now() + timeout;
    loop {
        let snap = s.snapshot();
        if pred(&snap) {
            return Ok(snap);
        }
        if Instant::now() >= deadline {
            return Err(snap);
        }
        thread::sleep(Duration::from_micros(200));
    }
}
