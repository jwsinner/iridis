//! The debug model: breakpoints keyed by file and line, the paused-process set (non-stop),
//! pending loads; and the immutable snapshots the session publishes (ADR 0532).
//!
//! The model is plain data owned by the session's worker. It never blocks and never does
//! I/O: commands and decoded inputs change it, and it queues the DEBUG requests it needs
//! (at most [`MAX_IN_FLIGHT`] outstanding). Every input carries the *link* (the session's
//! connection generation, +1 per bind) it came from; inputs of an older link are dropped.
//! Within a link, answers and events are ordered by the helper's sequence numbers, so an
//! answer overtaken by a newer event (a `pending` BREAKPOINT_SET answer after its
//! BREAKPOINT_RESOLVED, a CONTINUE answer after the process stopped again) never undoes it.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ide_runtime::helper::source::Difference;

use crate::decode::{
    self, BreakpointList, BreakpointMsg, BreakpointWire, ContinuedMsg, FramesMsg, Info, Limits,
    PausedList, PausedWire, PendingWire, PidMsg, Status, StepMsg, SteppingWire, Stop, Text,
    WirePid,
};
use crate::features::Features;
use crate::wire::{self, MessageTarget, ProcId, Scope, StepKind, encode, event, method};

pub mod beam;

pub use beam::{BeamCommand, BeamState, Notice, NoticeKind};
use beam::{BeamAnswer, BeamKind};

/// Most DEBUG requests the session keeps outstanding; the rest wait in its queue. The
/// connection's limit (16) is shared with the runtime views' requests.
pub const MAX_IN_FLIGHT: usize = 8;
/// Breakpoints the store holds (the engine's own limit).
pub const MAX_BREAKPOINTS: usize = 4096;
/// Paused processes the model tracks (more are counted in [`Stats::paused_dropped`]).
pub const MAX_PAUSED: usize = 4096;

/// Host timeout of BREAKPOINT_SET (instrumenting a module recompiles it).
const SET_TIMEOUT: Duration = Duration::from_secs(30);
/// Host timeout of the other DEBUG requests (above the helper's own 6 s limit).
const REQ_TIMEOUT: Duration = Duration::from_secs(10);

/// Index of a file path in the snapshot's file table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// Index of a module name in the snapshot's module table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleId(pub u32);

/// A breakpoint of the store; stable for the session's life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BreakpointId(pub u32);

/// A paused process of one link (ADR 0062's generation-checked handle): commands with a
/// handle of an older link fail with [`CommandError::Stale`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProcessHandle {
    /// The link (connection generation) it belongs to.
    pub link: u32,
    /// The process.
    pub pid: ProcId,
}

/// Where a breakpoint stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BpState {
    /// Not sent: no connection, the debugger is unavailable, or the session detached.
    Unarmed,
    /// BREAKPOINT_SET is queued or in flight.
    Sending,
    /// The engine's resolution.
    Resolved {
        /// Status.
        status: Status,
        /// The line it stops at (verified, moved).
        line: Option<u32>,
        /// Why not verified (`not_in_function`, `stale_beam`, ...).
        reason: Option<Box<str>>,
    },
    /// The request failed (module not found on the code path, too many breakpoints...).
    Failed(Box<str>),
}

impl BpState {
    /// Resolved to a line the engine stops at (verified or moved).
    pub fn is_armed(&self) -> bool {
        matches!(self, BpState::Resolved { status, .. } if status.is_armed())
    }

    fn resolution(&self) -> Option<(Status, Option<u32>)> {
        match self {
            BpState::Resolved { status, line, .. } => Some((*status, *line)),
            _ => None,
        }
    }
}

/// A breakpoint's resolution after a re-arm, against the one before the connection changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rearm {
    /// Never re-armed (first link, or not resolved before).
    First,
    /// Re-armed with the same status and line.
    Same,
    /// Re-armed differently (the code changed, or a module did not load).
    Changed {
        /// Status before.
        status: Status,
        /// Line before.
        line: Option<u32>,
    },
}

/// The VM's word on the module's source (the E-04 link, ADR 0295), checked once per module
/// and link after the breakpoint resolves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceCheck {
    /// Not checked yet (or the helper has no SOURCE).
    Unchecked,
    /// Compiled from this file; `differences` say why lines may not match (the file
    /// changed after the compile, the VM runs older code, unsaved edits...).
    Matches(Vec<Difference>),
    /// The module was compiled from another file: the index's module is not the VM's.
    OtherFile(PathBuf),
    /// The VM does not know (no compile info, not loaded).
    Unknown,
}

/// One breakpoint of the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breakpoint {
    /// Identity.
    pub id: BreakpointId,
    /// The editor file.
    pub file: FileId,
    /// The editor line (1-based), as requested.
    pub line: u32,
    /// The module the line belongs to (from the workspace index, [`crate::locate`]).
    pub module: ModuleId,
    /// Which processes it stops.
    pub scope: Scope,
    /// Where it stands.
    pub state: BpState,
    /// The first function that has the line, `(name, arity)`.
    pub function: Option<(Box<str>, u8)>,
    /// Hits that stopped a process, as the engine counts them.
    pub hits: u64,
    /// The latest re-arm against the previous connection's resolution.
    pub rearm: Rearm,
    /// The E-04 source check.
    pub source: SourceCheck,
    /// Link of the current state (0: never sent).
    pub link: u32,
    seq: u64,
    prior: Option<(Status, Option<u32>)>,
}

/// Host-side times of one stop, in ns since the Unix epoch (the VM's clock is the same
/// host's clock).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StopTiming {
    /// The guard received the hit (VM).
    pub t_hit_ns: Option<i64>,
    /// The engine sent the event (VM).
    pub t_sent_ns: Option<i64>,
    /// The session's worker took the event from the lane.
    pub popped_ns: i64,
    /// The event was decoded and applied; the snapshot that shows it is published next.
    pub model_ns: i64,
}

/// A paused process.
#[derive(Clone, Debug)]
pub struct Paused {
    /// Its handle.
    pub handle: ProcessHandle,
    /// The stop: where, why, frames and the top frame's variables.
    pub stop: Arc<Stop>,
    /// The breakpoint that stopped it.
    pub breakpoint: Option<BreakpointId>,
    /// Times.
    pub timing: StopTiming,
    /// The latest FRAMES answer for this stop.
    pub frames: Option<Arc<FramesMsg>>,
    /// CONTINUE was sent; RESUMED not seen yet.
    pub resuming: bool,
    seq: u64,
}

/// A process running a step (DBG-04): a step resumed it and it has not stopped again.
/// Every other process keeps running; this one stops at the step's next line (or a
/// breakpoint on the way), or its step ends with STEP_ENDED (cancelled) or its exit.
#[derive(Clone, Debug)]
pub struct Stepping {
    /// Its handle.
    pub handle: ProcessHandle,
    /// The step.
    pub kind: StepKind,
    /// When the session saw it resume for the step (ns since the Unix epoch).
    pub since_ns: i64,
    /// The process its step into continued in ("continued in process X"), which stopped
    /// there; this one runs on and stops at its own next line.
    pub continued_in: Option<ProcId>,
    seq: u64,
}

/// A module whose instrumentation or restore waits for old code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingLoad {
    /// Module.
    pub module: ModuleId,
    /// Instrumenting (else restoring).
    pub instrument: bool,
    /// Processes still in the old code.
    pub pids: Vec<ProcId>,
}

/// The session's connection, as the UI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// No connection bound yet.
    Unbound,
    /// DEBUG_INFO sent.
    Attaching,
    /// The engine answered.
    Attached {
        /// Engine schema.
        schema: i64,
        /// OTP release of the VM.
        otp: Box<str>,
    },
    /// The VM cannot be debugged (no `+D`, OTP < 29): the capability is absent.
    Unavailable,
    /// Another debugger holds the node's slot.
    Busy {
        /// Its pid, as text.
        holder: Option<Box<str>>,
    },
    /// The connection ended; the engine resumed every paused process.
    Lost(Box<str>),
    /// The session detached: the engine resumed everyone and restored the modules.
    Detached,
}

/// Counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// DEBUG events taken from the lane.
    pub events: u64,
    /// STOPPED events applied.
    pub stops: u64,
    /// Events or answers that failed to decode (dropped, counted).
    pub decode_errors: u64,
    /// Inputs of an older link dropped.
    pub stale: u64,
    /// Snapshots published.
    pub publishes: u64,
    /// Requests sent.
    pub requests: u64,
    /// Paused processes not tracked (beyond [`MAX_PAUSED`]).
    pub paused_dropped: u64,
}

/// An immutable view of the model, swapped in whole (ADR 0532).
#[derive(Clone, Debug)]
pub struct DebugSnapshot {
    /// +1 per publish.
    pub version: u64,
    /// The current link (connection generation, +1 per bind or re-attach).
    pub link: u32,
    /// The connection.
    pub state: LinkState,
    /// Breakpoints by (file, line).
    pub breakpoints: Arc<Vec<Breakpoint>>,
    /// Paused processes by pid.
    pub paused: Arc<Vec<Paused>>,
    /// Processes running a step, by pid (DBG-04).
    pub stepping: Arc<Vec<Stepping>>,
    /// Pending loads.
    pub pending: Arc<Vec<PendingLoad>>,
    /// File table ([`FileId`] → path).
    pub files: Arc<Vec<PathBuf>>,
    /// Module table ([`ModuleId`] → `Elixir.Shop.Catalog`).
    pub modules: Arc<Vec<Box<str>>>,
    /// Node table ([`ProcId::node`] → node name).
    pub nodes: Arc<Vec<Box<str>>>,
    /// Counters.
    pub stats: Stats,
    /// The latest command or request failure, for the UI's status line.
    pub last_error: Option<Arc<CommandError>>,
    /// What the attached engine can do ([`Features::NONE`] unless attached; ADR 0550).
    pub features: Features,
    /// Mailboxes, callers, call histories, options and notices (DBG-07).
    pub beam: Arc<BeamState>,
}

impl DebugSnapshot {
    /// The path of `f`.
    pub fn file(&self, f: FileId) -> &Path {
        self.files.get(f.0 as usize).map_or(Path::new(""), |p| p)
    }

    /// The name of `m`.
    pub fn module(&self, m: ModuleId) -> &str {
        self.modules.get(m.0 as usize).map_or("", |s| s)
    }

    /// The node name of `p`.
    pub fn node(&self, p: ProcId) -> &str {
        self.nodes.get(p.node as usize).map_or("", |s| s)
    }

    /// The breakpoint at `file`:`line`, if any.
    pub fn breakpoint_at(&self, file: &Path, line: u32) -> Option<&Breakpoint> {
        let f = self.files.iter().position(|p| p == file)? as u32;
        self.breakpoints
            .binary_search_by(|b| (b.file.0, b.line).cmp(&(f, line)))
            .ok()
            .map(|i| &self.breakpoints[i])
    }

    /// The breakpoint `id`.
    pub fn breakpoint(&self, id: BreakpointId) -> Option<&Breakpoint> {
        self.breakpoints.iter().find(|b| b.id == id)
    }

    /// The process `h` (of the current link) if it is running a step.
    pub fn stepping(&self, h: ProcessHandle) -> Option<&Stepping> {
        if h.link != self.link {
            return None;
        }
        self.stepping
            .binary_search_by(|p| p.handle.pid.cmp(&h.pid))
            .ok()
            .map(|i| &self.stepping[i])
    }

    /// The paused process `h` (of the current link).
    pub fn paused(&self, h: ProcessHandle) -> Option<&Paused> {
        if h.link != self.link {
            return None;
        }
        self.paused
            .binary_search_by(|p| p.handle.pid.cmp(&h.pid))
            .ok()
            .map(|i| &self.paused[i])
    }
}

/// Why a command did not take effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    /// The session's command queue is full; retry.
    Busy,
    /// The handle belongs to an older link (the connection changed since).
    Stale {
        /// The handle's link.
        handle: u32,
        /// The current link.
        current: u32,
    },
    /// No connection (or the debugger is unavailable or detached).
    NotConnected,
    /// The process is not paused (any more).
    NotPaused,
    /// No breakpoint there.
    NoBreakpoint,
    /// The store is full.
    TooManyBreakpoints,
    /// The helper or the engine refused or failed the request.
    Failed {
        /// The DEBUG method.
        method: u16,
        /// The error's code (channel or application), when there is one.
        code: Option<u16>,
        /// Its message.
        message: Box<str>,
    },
    /// The session ended.
    Ended,
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandError::Busy => f.write_str("the debugger is busy; try again"),
            CommandError::Stale { .. } => {
                f.write_str("the process belongs to an earlier connection to the VM")
            }
            CommandError::NotConnected => f.write_str("not connected to a debuggable VM"),
            CommandError::NotPaused => f.write_str("the process is not paused"),
            CommandError::NoBreakpoint => f.write_str("no breakpoint there"),
            CommandError::TooManyBreakpoints => f.write_str("too many breakpoints"),
            CommandError::Failed { message, .. } => f.write_str(message),
            CommandError::Ended => f.write_str("the debug session ended"),
        }
    }
}

impl std::error::Error for CommandError {}

/// A UI command.
#[derive(Clone, Debug)]
pub enum Command {
    /// Set (or re-scope) the breakpoint at `file`:`line` in `module`.
    SetBreakpoint {
        /// Editor file.
        file: PathBuf,
        /// Editor line (1-based).
        line: u32,
        /// VM module name ([`crate::locate::module_at_line`]).
        module: Box<str>,
        /// Scope.
        scope: Scope,
    },
    /// Remove the breakpoint at `file`:`line`.
    ClearBreakpoint {
        /// Editor file.
        file: PathBuf,
        /// Editor line.
        line: u32,
    },
    /// Resume a paused process (or cancel the step of a stepping one: it runs on).
    Continue(ProcessHandle),
    /// Step a paused process over, into or out of its line (DBG-04). [`StepKind::RunTo`]
    /// is [`Command::RunTo`].
    Step(ProcessHandle, StepKind),
    /// Resume a paused process until it reaches `file`:`line` (run to cursor, DBG-04).
    RunTo {
        /// The paused process.
        handle: ProcessHandle,
        /// Editor file.
        file: PathBuf,
        /// Editor line (1-based).
        line: u32,
        /// VM module name ([`crate::locate::module_at_line`]); `None`: the session reads
        /// it from the file.
        module: Option<Box<str>>,
    },
    /// Dependency packages (application names) a step into may instrument and enter,
    /// besides project code (DBG-04). Sent now and at every attach.
    StepPackages(Vec<Box<str>>),
    /// Frames of a paused process with the variables of one frame (`None`: the top).
    Frames(ProcessHandle, Option<u32>),
    /// Re-read the paused set and the breakpoints from the engine.
    Refresh,
    /// The IDE compiled these modules (`None`: all breakpoint modules).
    ModulesChanged(Option<Vec<Box<str>>>),
    /// Detach the engine: everyone resumes, modules are restored; the store is kept.
    Detach,
    /// Attach again after [`Command::Detach`] on the same connection, re-arming the store.
    Attach,
    /// Mailboxes, callers, break on raise, call history (DBG-07).
    Beam(BeamCommand),
}

/// What an answer is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Attach,
    SetBp(BreakpointId),
    ClearBp,
    Continue(ProcId),
    Step(ProcId),
    RunTo(ProcId),
    StepOptions,
    Frames(ProcId),
    Paused,
    List,
    ModulesChanged,
    Detach,
    Source(ModuleId),
    Beam(BeamKind),
}

/// A request the model wants sent.
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub link: u32,
    pub kind: Kind,
    pub method: u16,
    pub payload: Vec<u8>,
    pub timeout: Duration,
    /// SOURCE: the module name (sent with `RuntimeClient::source`, not as DEBUG).
    pub source_module: Option<Box<str>>,
}

/// A decoded answer.
#[derive(Debug)]
pub(crate) enum Answer {
    Info(Info),
    Breakpoint(BreakpointMsg),
    /// BREAKPOINT_CLEAR: what happens next arrives as events.
    Cleared,
    /// CONTINUE: RESUMED follows.
    Continued,
    /// STEP, RUN_TO: RESUMED follows, then STOPPED.
    Step(StepMsg),
    Frames(FramesMsg),
    Paused(PausedList),
    List(BreakpointList),
    Empty,
    Detached,
    Source(SourceCheck),
    Beam(BeamAnswer),
}

/// An answer on its way to the model.
#[derive(Debug)]
pub(crate) struct Reply {
    pub link: u32,
    pub kind: Kind,
    /// The helper's sequence number of the answer (0 for errors and host-side failures).
    pub seq: u64,
    pub result: Result<Answer, CommandError>,
}

pub(crate) struct Model {
    limits: Limits,
    version: u64,
    link: u32,
    state: LinkState,
    caps_source: bool,
    features: Features,
    files: Arc<Vec<PathBuf>>,
    modules: Arc<Vec<Box<str>>>,
    nodes: Arc<Vec<Box<str>>>,
    breakpoints: Arc<Vec<Breakpoint>>,
    paused: Arc<Vec<Paused>>,
    stepping: Arc<Vec<Stepping>>,
    pending: Arc<Vec<PendingLoad>>,
    /// STEP_OPTIONS: the project root and opted-in packages.
    step_root: Option<Box<str>>,
    step_packages: Vec<Box<str>>,
    /// STEP_OPTIONS went out in this link (sent before its first step).
    step_options_sent: bool,
    next_bp: u32,
    stats: Stats,
    last_error: Option<Arc<CommandError>>,
    /// Modules whose source was checked (or asked) in this link, sorted.
    source_asked: Vec<ModuleId>,
    queue: VecDeque<Request>,
    in_flight: usize,
    dirty: bool,
    /// DBG-07.
    beam: Arc<BeamState>,
    next_notice: u64,
}

fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

impl Model {
    pub fn new(limits: Limits) -> Model {
        Model {
            limits,
            version: 0,
            link: 0,
            state: LinkState::Unbound,
            caps_source: false,
            features: Features::NONE,
            files: Arc::new(Vec::new()),
            modules: Arc::new(Vec::new()),
            nodes: Arc::new(Vec::new()),
            breakpoints: Arc::new(Vec::new()),
            paused: Arc::new(Vec::new()),
            stepping: Arc::new(Vec::new()),
            pending: Arc::new(Vec::new()),
            step_root: None,
            step_packages: Vec::new(),
            step_options_sent: false,
            next_bp: 1,
            stats: Stats::default(),
            last_error: None,
            source_asked: Vec::new(),
            queue: VecDeque::new(),
            in_flight: 0,
            dirty: true,
            beam: Arc::new(BeamState::default()),
            next_notice: 0,
        }
    }

    pub fn link(&self) -> u32 {
        self.link
    }

    /// What a step into may instrument (STEP_OPTIONS, sent before a link's first step):
    /// code under `project_root` (the VM's working directory when `None`) and these
    /// packages.
    pub fn set_step_options(&mut self, project_root: Option<&Path>, packages: Vec<Box<str>>) {
        self.step_root = project_root.map(|p| p.to_string_lossy().into());
        self.step_packages = packages;
    }

    /// Before the first step of a link: the engine handles requests in order, so the
    /// options apply to that step.
    fn ensure_step_options(&mut self) {
        if !self.step_options_sent {
            self.push_step_options();
        }
    }

    fn push_step_options(&mut self) {
        self.step_options_sent = true;
        let names: Vec<&str> = self.step_packages.iter().map(|s| &**s).collect();
        let payload = encode::step_options(self.step_root.as_deref(), &names);
        self.push_req(Kind::StepOptions, method::STEP_OPTIONS, payload);
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    fn connected(&self) -> bool {
        matches!(
            self.state,
            LinkState::Attaching | LinkState::Attached { .. }
        )
    }

    // -----------------------------------------------------------------------------------
    // Interning (tables are append-only)

    fn file_id(&mut self, p: &Path) -> FileId {
        if let Some(i) = self.files.iter().position(|f| f == p) {
            return FileId(i as u32);
        }
        Arc::make_mut(&mut self.files).push(p.to_path_buf());
        FileId(self.files.len() as u32 - 1)
    }

    fn find_file(&self, p: &Path) -> Option<FileId> {
        self.files
            .iter()
            .position(|f| f == p)
            .map(|i| FileId(i as u32))
    }

    fn module_id(&mut self, m: &str) -> ModuleId {
        if let Some(i) = self.find_module(m) {
            return i;
        }
        Arc::make_mut(&mut self.modules).push(m.into());
        ModuleId(self.modules.len() as u32 - 1)
    }

    fn find_module(&self, m: &str) -> Option<ModuleId> {
        self.modules
            .iter()
            .position(|x| &**x == m)
            .map(|i| ModuleId(i as u32))
    }

    fn node_ix(&mut self, n: &str) -> u16 {
        if let Some(i) = self.nodes.iter().position(|x| &**x == n) {
            return i as u16;
        }
        if self.nodes.len() >= usize::from(u16::MAX) {
            return u16::MAX;
        }
        Arc::make_mut(&mut self.nodes).push(n.into());
        self.nodes.len() as u16 - 1
    }

    fn proc_id(&mut self, text: &Text, p: WirePid) -> ProcId {
        ProcId {
            node: self.node_ix(text.get(p.node)),
            id: p.id,
            serial: p.serial,
            creation: p.creation,
        }
    }

    fn node_name(&self, p: ProcId) -> Box<str> {
        self.nodes
            .get(p.node as usize)
            .cloned()
            .unwrap_or_else(|| "nonode@nohost".into())
    }

    // -----------------------------------------------------------------------------------
    // Requests

    fn push_req(&mut self, kind: Kind, method: u16, payload: Vec<u8>) {
        let timeout = if method == method::BREAKPOINT_SET {
            SET_TIMEOUT
        } else {
            REQ_TIMEOUT
        };
        self.queue.push_back(Request {
            link: self.link,
            kind,
            method,
            payload,
            timeout,
            source_module: None,
        });
    }

    /// The next request to send, if the in-flight bound allows one.
    pub fn next_request(&mut self) -> Option<Request> {
        if self.in_flight >= MAX_IN_FLIGHT {
            return None;
        }
        let r = self.queue.pop_front()?;
        self.in_flight += 1;
        self.stats.requests += 1;
        Some(r)
    }

    /// The request could not be sent now (the connection's in-flight limit); retried first.
    pub fn requeue(&mut self, r: Request) {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.stats.requests = self.stats.requests.saturating_sub(1);
        self.queue.push_front(r);
    }

    fn set_request(&mut self, id: BreakpointId) {
        let Some(b) = self.breakpoints.iter().find(|b| b.id == id) else {
            return;
        };
        let module = self.modules[b.module.0 as usize].clone();
        let node = match b.scope {
            Scope::Process(p)
            | Scope::Message {
                target: MessageTarget::Process(p),
                ..
            } => self.node_name(p),
            _ => "".into(),
        };
        let payload = encode::set_breakpoint(&module, b.line, &b.scope, &node);
        self.push_req(Kind::SetBp(id), method::BREAKPOINT_SET, payload);
    }

    // -----------------------------------------------------------------------------------
    // Binding

    /// A new connection: everything of the old link is stale; the store is re-armed.
    pub fn bind(&mut self, caps_debug: bool, caps_source: bool) {
        self.link += 1;
        self.caps_source = caps_source;
        self.queue.clear();
        self.in_flight = 0;
        self.source_asked.clear();
        self.clear_paused();
        if !self.pending.is_empty() {
            self.pending = Arc::new(Vec::new());
        }
        if !caps_debug {
            self.state = LinkState::Unavailable;
            self.unarm_all();
            self.dirty = true;
            return;
        }
        self.attach();
    }

    /// DEBUG_INFO, then BREAKPOINT_SET for every stored breakpoint (pipelined: the engine
    /// handles requests in order, and any DEBUG request starts it).
    fn attach(&mut self) {
        self.state = LinkState::Attaching;
        self.push_req(Kind::Attach, method::DEBUG_INFO, encode::empty());
        self.step_options_sent = false;
        let ids: Vec<BreakpointId> = self.breakpoints.iter().map(|b| b.id).collect();
        let link = self.link;
        for b in Arc::make_mut(&mut self.breakpoints).iter_mut() {
            if let Some(r) = b.state.resolution() {
                b.prior = Some(r);
            }
            b.state = BpState::Sending;
            b.link = link;
            b.seq = 0;
            b.source = SourceCheck::Unchecked;
        }
        for id in ids {
            self.set_request(id);
        }
        self.dirty = true;
    }

    fn unarm_all(&mut self) {
        if self.breakpoints.is_empty() {
            return;
        }
        for b in Arc::make_mut(&mut self.breakpoints).iter_mut() {
            if let Some(r) = b.state.resolution() {
                b.prior = Some(r);
            }
            b.state = BpState::Unarmed;
        }
    }

    /// Also clears the stepping set: both live in the engine of one link.
    fn clear_paused(&mut self) {
        if !self.paused.is_empty() {
            self.paused = Arc::new(Vec::new());
        }
        self.beam_clear();
        if !self.stepping.is_empty() {
            self.stepping = Arc::new(Vec::new());
        }
    }

    /// The link's connection ended (the lane closed).
    pub fn lost(&mut self, link: u32, reason: &str) {
        if link != self.link || !self.connected() {
            return;
        }
        self.state = LinkState::Lost(reason.into());
        // The engine resumes every paused process when its owner goes (DBG-02).
        self.clear_paused();
        self.unarm_all();
        self.queue.clear();
        self.dirty = true;
    }

    // -----------------------------------------------------------------------------------
    // Commands

    pub fn command(&mut self, cmd: Command) -> Result<(), CommandError> {
        let r = self.command_1(cmd);
        if let Err(e) = &r {
            self.last_error = Some(Arc::new(e.clone()));
            self.dirty = true;
        }
        r
    }

    fn command_1(&mut self, cmd: Command) -> Result<(), CommandError> {
        match cmd {
            Command::SetBreakpoint {
                file,
                line,
                module,
                scope,
            } => {
                if let Scope::Message { pattern, .. } = &scope
                    && let Err(e) = crate::pattern::parse(pattern)
                {
                    return Err(CommandError::Failed {
                        method: method::BREAKPOINT_SET,
                        code: None,
                        message: e.to_string().into(),
                    });
                }
                let f = self.file_id(&file);
                let m = self.module_id(&module);
                let link = self.link;
                let connected = self.connected();
                let pos = self
                    .breakpoints
                    .binary_search_by(|b| (b.file.0, b.line).cmp(&(f.0, line)));
                let id = match pos {
                    Ok(i) => {
                        let (old, old_line, sent) = {
                            let b = &self.breakpoints[i];
                            (
                                b.module,
                                b.line,
                                b.state != BpState::Unarmed && b.link == link,
                            )
                        };
                        if old != m && connected && sent {
                            // The line now belongs to another module: clear the old one.
                            let name = self.modules[old.0 as usize].clone();
                            let payload = encode::clear_breakpoint(&name, old_line);
                            self.push_req(Kind::ClearBp, method::BREAKPOINT_CLEAR, payload);
                        }
                        let b = &mut Arc::make_mut(&mut self.breakpoints)[i];
                        b.module = m;
                        b.scope = scope;
                        b.id
                    }
                    Err(i) => {
                        if self.breakpoints.len() >= MAX_BREAKPOINTS {
                            return Err(CommandError::TooManyBreakpoints);
                        }
                        let id = BreakpointId(self.next_bp);
                        self.next_bp += 1;
                        Arc::make_mut(&mut self.breakpoints).insert(
                            i,
                            Breakpoint {
                                id,
                                file: f,
                                line,
                                module: m,
                                scope,
                                state: BpState::Unarmed,
                                function: None,
                                hits: 0,
                                rearm: Rearm::First,
                                source: SourceCheck::Unchecked,
                                link: 0,
                                seq: 0,
                                prior: None,
                            },
                        );
                        id
                    }
                };
                if connected {
                    if let Some(b) = Arc::make_mut(&mut self.breakpoints)
                        .iter_mut()
                        .find(|b| b.id == id)
                    {
                        b.state = BpState::Sending;
                        b.link = link;
                    }
                    self.set_request(id);
                }
                self.dirty = true;
                Ok(())
            }
            Command::ClearBreakpoint { file, line } => {
                let f = self.find_file(&file).ok_or(CommandError::NoBreakpoint)?;
                let i = self
                    .breakpoints
                    .binary_search_by(|b| (b.file.0, b.line).cmp(&(f.0, line)))
                    .map_err(|_| CommandError::NoBreakpoint)?;
                let b = Arc::make_mut(&mut self.breakpoints).remove(i);
                // Sent in this link (even if its answer is still on the way): clear it in
                // the engine too. Requests are handled in order, so a SET in flight is
                // cleared right after.
                if self.connected() && b.link == self.link && b.state != BpState::Unarmed {
                    let module = self.modules[b.module.0 as usize].clone();
                    self.push_req(
                        Kind::ClearBp,
                        method::BREAKPOINT_CLEAR,
                        encode::clear_breakpoint(&module, b.line),
                    );
                }
                self.dirty = true;
                Ok(())
            }
            Command::Continue(h) => {
                let i = match self.paused_index(h) {
                    Ok(i) => Some(i),
                    // A stepping process: CONTINUE cancels its step.
                    Err(CommandError::NotPaused) if self.stepping_index(h).is_some() => None,
                    Err(e) => return Err(e),
                };
                let node = self.node_name(h.pid);
                if let Some(i) = i {
                    Arc::make_mut(&mut self.paused)[i].resuming = true;
                }
                self.push_req(
                    Kind::Continue(h.pid),
                    method::CONTINUE,
                    encode::continue_process(&node, h.pid),
                );
                self.dirty = true;
                Ok(())
            }
            Command::Step(h, kind) => {
                if kind == StepKind::RunTo {
                    return Err(CommandError::Failed {
                        method: method::STEP,
                        code: None,
                        message: "run to cursor needs a line (Command::RunTo)".into(),
                    });
                }
                let i = self.paused_index(h)?;
                let node = self.node_name(h.pid);
                Arc::make_mut(&mut self.paused)[i].resuming = true;
                self.ensure_step_options();
                self.push_req(
                    Kind::Step(h.pid),
                    method::STEP,
                    encode::step(&node, h.pid, kind),
                );
                self.dirty = true;
                Ok(())
            }
            Command::RunTo {
                handle,
                line,
                module,
                ..
            } => {
                let i = self.paused_index(handle)?;
                let module = module.ok_or_else(|| CommandError::Failed {
                    method: method::RUN_TO,
                    code: None,
                    message: "no module at that line".into(),
                })?;
                let node = self.node_name(handle.pid);
                Arc::make_mut(&mut self.paused)[i].resuming = true;
                self.ensure_step_options();
                self.push_req(
                    Kind::RunTo(handle.pid),
                    method::RUN_TO,
                    encode::run_to(&node, handle.pid, &module, line),
                );
                self.dirty = true;
                Ok(())
            }
            Command::StepPackages(packages) => {
                self.step_packages = packages;
                if self.connected() && self.step_options_sent {
                    self.push_step_options();
                }
                Ok(())
            }
            Command::Frames(h, frame) => {
                self.paused_index(h)?;
                let node = self.node_name(h.pid);
                self.push_req(
                    Kind::Frames(h.pid),
                    method::FRAMES,
                    encode::frames(&node, h.pid, frame),
                );
                Ok(())
            }
            Command::Refresh => {
                if !self.connected() {
                    return Err(CommandError::NotConnected);
                }
                self.push_req(Kind::Paused, method::PAUSED, encode::empty());
                self.push_req(Kind::List, method::BREAKPOINT_LIST, encode::empty());
                Ok(())
            }
            Command::ModulesChanged(ms) => {
                if !self.connected() {
                    return Err(CommandError::NotConnected);
                }
                let payload = match &ms {
                    None => encode::modules_changed(None),
                    Some(v) => {
                        let names: Vec<&str> = v.iter().map(|s| &**s).collect();
                        encode::modules_changed(Some(&names))
                    }
                };
                self.push_req(Kind::ModulesChanged, method::MODULES_CHANGED, payload);
                // A breakpoint the engine refused (its module was not on the code path yet:
                // set while Mix was still starting the VM) is sent again (DBG-10).
                let link = self.link;
                let any = self
                    .breakpoints
                    .iter()
                    .any(|b| matches!(b.state, BpState::Failed(_)));
                let failed: Vec<BreakpointId> = if !any {
                    Vec::new()
                } else {
                    Arc::make_mut(&mut self.breakpoints)
                        .iter_mut()
                        .filter(|b| matches!(b.state, BpState::Failed(_)))
                        .map(|b| {
                            b.state = BpState::Sending;
                            b.link = link;
                            b.id
                        })
                        .collect()
                };
                for id in failed {
                    self.set_request(id);
                }
                self.dirty = true;
                Ok(())
            }
            Command::Detach => {
                if !self.connected() {
                    return Err(CommandError::NotConnected);
                }
                self.push_req(Kind::Detach, method::DEBUG_DETACH, encode::empty());
                Ok(())
            }
            Command::Attach => {
                if self.link == 0 || matches!(self.state, LinkState::Unavailable) {
                    return Err(CommandError::NotConnected);
                }
                if self.connected() {
                    return Ok(());
                }
                if matches!(self.state, LinkState::Lost(_)) {
                    return Err(CommandError::NotConnected);
                }
                // Same connection, a new engine: older handles are stale.
                self.link += 1;
                self.source_asked.clear();
                self.clear_paused();
                self.attach();
                Ok(())
            }
            Command::Beam(c) => self.beam_command(c),
        }
    }

    fn stepping_index(&self, h: ProcessHandle) -> Option<usize> {
        if h.link != self.link {
            return None;
        }
        self.stepping
            .binary_search_by(|p| p.handle.pid.cmp(&h.pid))
            .ok()
    }

    fn paused_index(&self, h: ProcessHandle) -> Result<usize, CommandError> {
        if h.link != self.link {
            return Err(CommandError::Stale {
                handle: h.link,
                current: self.link,
            });
        }
        if !self.connected() {
            return Err(CommandError::NotConnected);
        }
        self.paused
            .binary_search_by(|p| p.handle.pid.cmp(&h.pid))
            .map_err(|_| CommandError::NotPaused)
    }

    // -----------------------------------------------------------------------------------
    // Events

    /// One event from the lane of `link`.
    pub fn event(&mut self, link: u32, ev_method: u16, seq: u64, payload: &[u8], popped_ns: i64) {
        self.stats.events += 1;
        if link != self.link {
            self.stats.stale += 1;
            return;
        }
        let lim = self.limits;
        let r = match ev_method {
            event::STOPPED => {
                decode::stopped(payload, &lim).map(|s| self.stopped(seq, s, popped_ns))
            }
            event::RESUMED => decode::pid_msg(payload, &lim).map(|m| self.resumed(seq, &m)),
            event::PROCESS_EXITED => decode::pid_msg(payload, &lim).map(|m| {
                self.resumed(seq, &m);
                self.step_over(seq, &m.text, m.pid);
            }),
            event::STEP_ENDED => {
                decode::pid_msg(payload, &lim).map(|m| self.step_over(seq, &m.text, m.pid))
            }
            event::STEP_CONTINUED => {
                decode::continued(payload, &lim).map(|m| self.continued(seq, &m))
            }
            event::BREAKPOINT_RESOLVED => {
                decode::breakpoint(payload, &lim).map(|m| self.resolved(seq, &m.text, &m.bp))
            }
            event::INSTRUMENT_PENDING => {
                decode::pending(payload, &lim).map(|m| self.pending_load(&m.text, &m.pending))
            }
            m if beam::is_event(m) => {
                if self.beam_event(m, payload).is_err() {
                    self.stats.decode_errors += 1;
                }
                Ok(())
            }
            // Additive schema: unknown events are ignored.
            _ => Ok(()),
        };
        if r.is_err() {
            self.stats.decode_errors += 1;
        }
    }

    fn breakpoint_ids(&self, module: &str, line: u32) -> impl Iterator<Item = usize> + '_ {
        let m = self.find_module(module);
        self.breakpoints
            .iter()
            .enumerate()
            .filter(move |(_, b)| Some(b.module) == m && b.line == line)
            .map(|(i, _)| i)
    }

    fn stopped(&mut self, seq: u64, stop: Stop, popped_ns: i64) {
        let pid = self.proc_id(&stop.text, stop.paused.pid);
        let bp = stop.paused.breakpoint.and_then(|(m, l)| {
            let m = stop.text.get(m);
            self.breakpoint_ids(m, l)
                .next()
                .map(|i| self.breakpoints[i].id)
        });
        let timing = StopTiming {
            t_hit_ns: stop.paused.t_hit_ns,
            t_sent_ns: stop.t_sent_ns,
            popped_ns,
            model_ns: 0,
        };
        self.insert_paused(pid, seq, Arc::new(stop), bp, timing);
        // A stop ends the process's step (its own, or a breakpoint on the way).
        self.remove_stepping(pid, seq);
        self.stats.stops += 1;
    }

    fn insert_paused(
        &mut self,
        pid: ProcId,
        seq: u64,
        stop: Arc<Stop>,
        bp: Option<BreakpointId>,
        mut timing: StopTiming,
    ) {
        let handle = ProcessHandle {
            link: self.link,
            pid,
        };
        let pos = self.paused.binary_search_by(|p| p.handle.pid.cmp(&pid));
        match pos {
            Ok(i) if self.paused[i].seq > seq => return,
            Err(_) if self.paused.len() >= MAX_PAUSED => {
                self.stats.paused_dropped += 1;
                return;
            }
            _ => {}
        }
        timing.model_ns = now_ns();
        let entry = Paused {
            handle,
            stop,
            breakpoint: bp,
            timing,
            frames: None,
            resuming: false,
            seq,
        };
        let v = Arc::make_mut(&mut self.paused);
        match pos {
            Ok(i) => v[i] = entry,
            Err(i) => v.insert(i, entry),
        }
        self.dirty = true;
    }

    fn resumed(&mut self, seq: u64, m: &PidMsg) {
        let pid = self.proc_id(&m.text, m.pid);
        if let Ok(i) = self.paused.binary_search_by(|p| p.handle.pid.cmp(&pid))
            && self.paused[i].seq < seq
        {
            Arc::make_mut(&mut self.paused).remove(i);
            self.dirty = true;
            self.beam_resumed(pid);
        }
        if let Some(kind) = m.step {
            self.insert_stepping(pid, seq, kind);
        }
    }

    fn insert_stepping(&mut self, pid: ProcId, seq: u64, kind: StepKind) {
        let pos = self.stepping.binary_search_by(|p| p.handle.pid.cmp(&pid));
        match pos {
            Ok(i) if self.stepping[i].seq > seq => return,
            Err(_) if self.stepping.len() >= MAX_PAUSED => {
                self.stats.paused_dropped += 1;
                return;
            }
            _ => {}
        }
        // Stopped again since (a newer STOPPED): the step is over already.
        if let Ok(i) = self.paused.binary_search_by(|p| p.handle.pid.cmp(&pid))
            && self.paused[i].seq > seq
        {
            return;
        }
        let entry = Stepping {
            handle: ProcessHandle {
                link: self.link,
                pid,
            },
            kind,
            since_ns: now_ns(),
            continued_in: None,
            seq,
        };
        let v = Arc::make_mut(&mut self.stepping);
        match pos {
            Ok(i) => v[i] = entry,
            Err(i) => v.insert(i, entry),
        }
        self.dirty = true;
    }

    fn remove_stepping(&mut self, pid: ProcId, seq: u64) {
        if let Ok(i) = self.stepping.binary_search_by(|p| p.handle.pid.cmp(&pid))
            && self.stepping[i].seq < seq
        {
            Arc::make_mut(&mut self.stepping).remove(i);
            self.dirty = true;
        }
    }

    /// The step of `p` ended without a stop (cancelled, or the process exited).
    fn step_over(&mut self, seq: u64, text: &Text, p: WirePid) {
        let pid = self.proc_id(text, p);
        self.remove_stepping(pid, seq);
    }

    fn continued(&mut self, seq: u64, m: &ContinuedMsg) {
        let from = self.proc_id(&m.text, m.pid);
        let to = self.proc_id(&m.text, m.to);
        if let Ok(i) = self.stepping.binary_search_by(|p| p.handle.pid.cmp(&from))
            && self.stepping[i].seq < seq
        {
            Arc::make_mut(&mut self.stepping)[i].continued_in = Some(to);
            self.dirty = true;
        }
    }

    /// The engine's stepping list at `seq` (INFO): entries newer than it stay.
    fn reconcile_stepping(&mut self, seq: u64, text: &Text, list: &[SteppingWire]) {
        let mut keep: Vec<Stepping> = self
            .stepping
            .iter()
            .filter(|p| p.seq > seq)
            .cloned()
            .collect();
        for w in list {
            let pid = self.proc_id(text, w.pid);
            if keep.iter().any(|p| p.handle.pid == pid) || keep.len() >= MAX_PAUSED {
                continue;
            }
            if let Ok(i) = self.stepping.binary_search_by(|p| p.handle.pid.cmp(&pid)) {
                keep.push(self.stepping[i].clone());
                continue;
            }
            keep.push(Stepping {
                handle: ProcessHandle {
                    link: self.link,
                    pid,
                },
                kind: w.kind,
                since_ns: now_ns(),
                continued_in: None,
                seq,
            });
        }
        keep.sort_by_key(|a| a.handle.pid);
        self.stepping = Arc::new(keep);
        self.dirty = true;
    }

    fn resolved(&mut self, seq: u64, text: &Text, w: &BreakpointWire) {
        let module = text.get(w.module);
        let idx: Vec<usize> = self.breakpoint_ids(module, w.requested_line).collect();
        if idx.is_empty() {
            return;
        }
        let link = self.link;
        let mut armed = false;
        let mut mid = None;
        for i in idx {
            let b = &mut Arc::make_mut(&mut self.breakpoints)[i];
            if b.seq > seq {
                continue;
            }
            b.seq = seq;
            b.link = link;
            b.state = BpState::Resolved {
                status: w.status,
                line: w.line,
                reason: w.reason.map(|r| text.get(r).into()),
            };
            b.hits = b.hits.max(w.hits);
            b.function = w
                .functions
                .first()
                .map(|(f, a)| (Box::<str>::from(text.get(*f)), *a));
            if let Some(prior) = b.prior {
                b.rearm = if prior == (w.status, w.line) {
                    Rearm::Same
                } else {
                    Rearm::Changed {
                        status: prior.0,
                        line: prior.1,
                    }
                };
            }
            armed |= w.status.is_armed();
            mid = Some(b.module);
        }
        self.dirty = true;
        if armed && let Some(m) = mid {
            self.ask_source(m);
        }
    }

    fn ask_source(&mut self, m: ModuleId) {
        if !self.caps_source {
            return;
        }
        match self.source_asked.binary_search(&m) {
            Ok(_) => {}
            Err(i) => {
                self.source_asked.insert(i, m);
                let name = self.modules[m.0 as usize].clone();
                self.queue.push_back(Request {
                    link: self.link,
                    kind: Kind::Source(m),
                    method: 0,
                    payload: Vec::new(),
                    timeout: REQ_TIMEOUT,
                    source_module: Some(name),
                });
            }
        }
    }

    fn pending_load(&mut self, text: &Text, w: &PendingWire) {
        let m = self.module_id(text.get(w.module));
        let pids: Vec<ProcId> = w.pids.iter().map(|p| self.proc_id(text, *p)).collect();
        let v = Arc::make_mut(&mut self.pending);
        v.retain(|p| p.module != m);
        v.push(PendingLoad {
            module: m,
            instrument: w.instrument,
            pids,
        });
        self.dirty = true;
    }

    // -----------------------------------------------------------------------------------
    // Answers

    pub fn reply(&mut self, r: Reply) {
        if r.link == self.link {
            self.in_flight = self.in_flight.saturating_sub(1);
        } else {
            self.stats.stale += 1;
            return;
        }
        let seq = r.seq;
        let answer = match r.result {
            Ok(a) => a,
            Err(e) => return self.failed(r.kind, e),
        };
        match (r.kind, answer) {
            (Kind::Attach, Answer::Info(info)) => self.attached(seq, info),
            (Kind::SetBp(id), Answer::Breakpoint(m)) => {
                // Matched by id: a line set twice is answered for the entry it was sent for.
                if self.breakpoints.iter().any(|b| b.id == id) {
                    self.resolved(seq, &m.text, &m.bp);
                }
            }
            (Kind::RunTo(pid), Answer::Step(m)) if m.status == Some(Status::Unverified) => {
                // Nothing to run to: the engine left the process paused.
                if let Ok(i) = self.paused.binary_search_by(|p| p.handle.pid.cmp(&pid)) {
                    Arc::make_mut(&mut self.paused)[i].resuming = false;
                }
                let mut message = String::from("that line cannot be stopped at");
                if let Some(r) = m.reason {
                    message.push_str(" (");
                    message.push_str(m.text.get(r));
                    message.push(')');
                }
                self.last_error = Some(Arc::new(CommandError::Failed {
                    method: method::RUN_TO,
                    code: None,
                    message: message.into(),
                }));
                self.dirty = true;
            }
            (Kind::Frames(pid), Answer::Frames(f)) => {
                if let Ok(i) = self.paused.binary_search_by(|p| p.handle.pid.cmp(&pid))
                    && self.paused[i].seq < seq
                {
                    Arc::make_mut(&mut self.paused)[i].frames = Some(Arc::new(f));
                    self.dirty = true;
                }
            }
            (Kind::Paused, Answer::Paused(l)) => self.reconcile_paused(seq, &l.text, &l.paused),
            (Kind::List, Answer::List(l)) => {
                for b in &l.breakpoints {
                    self.resolved(seq, &l.text, b);
                }
            }
            (Kind::Detach, Answer::Detached) => {
                self.state = LinkState::Detached;
                self.clear_paused();
                self.unarm_all();
                self.queue.clear();
                self.dirty = true;
            }
            (Kind::Source(m), Answer::Source(check)) => {
                for b in Arc::make_mut(&mut self.breakpoints).iter_mut() {
                    if b.module == m {
                        b.source = check.clone();
                    }
                }
                self.dirty = true;
            }
            (Kind::Beam(k), Answer::Beam(a)) => self.beam_reply(k, a),
            // CONTINUE, CLEAR, MODULES_CHANGED: the events say what happened.
            _ => {}
        }
    }

    fn failed(&mut self, kind: Kind, e: CommandError) {
        match kind {
            Kind::Attach => {
                self.state = match &e {
                    CommandError::Failed {
                        code: Some(wire::code::DEBUGGER_BUSY),
                        message,
                        ..
                    } => LinkState::Busy {
                        holder: Some(message.clone()),
                    },
                    CommandError::Failed { code: Some(5), .. } => LinkState::Unavailable,
                    _ => LinkState::Lost(e.to_string().into()),
                };
                if !self.connected() {
                    self.queue.clear();
                    self.unarm_all();
                }
            }
            Kind::SetBp(id) => {
                let connected = self.connected();
                if let Some(b) = Arc::make_mut(&mut self.breakpoints)
                    .iter_mut()
                    .find(|b| b.id == id)
                {
                    b.state = if connected {
                        BpState::Failed(e.to_string().into())
                    } else {
                        BpState::Unarmed
                    };
                }
            }
            // An engine before DBG-04 has no STEP_OPTIONS (UNKNOWN_METHOD): nothing to show.
            Kind::StepOptions => return,
            Kind::Continue(pid) | Kind::Step(pid) | Kind::RunTo(pid) => {
                if let Ok(i) = self.paused.binary_search_by(|p| p.handle.pid.cmp(&pid)) {
                    if e == CommandError::NotPaused {
                        // Gone already (detached, exited): the engine no longer has it.
                        Arc::make_mut(&mut self.paused).remove(i);
                    } else {
                        Arc::make_mut(&mut self.paused)[i].resuming = false;
                    }
                }
            }
            Kind::Source(m) => {
                for b in Arc::make_mut(&mut self.breakpoints).iter_mut() {
                    if b.module == m {
                        b.source = SourceCheck::Unknown;
                    }
                }
            }
            Kind::Beam(k) => {
                // An engine before DBG-07 has no BEAM_OPTIONS: nothing to show.
                if self.beam_failed(k, &e) {
                    return;
                }
            }
            _ => {}
        }
        self.last_error = Some(Arc::new(e));
        self.dirty = true;
    }

    fn attached(&mut self, seq: u64, info: Info) {
        self.state = LinkState::Attached {
            schema: info.schema,
            otp: info.text.get(info.otp_release).into(),
        };
        self.features = info.features.unwrap_or(Features::SCHEMA_1);
        self.beam_attached();
        self.reconcile_paused(seq, &info.text, &info.paused);
        self.reconcile_stepping(seq, &info.text, &info.stepping);
        let mut pend = Vec::new();
        for p in &info.pending {
            let m = self.module_id(info.text.get(p.module));
            let pids = p
                .pids
                .iter()
                .map(|x| self.proc_id(&info.text, *x))
                .collect();
            pend.push(PendingLoad {
                module: m,
                instrument: p.instrument,
                pids,
            });
        }
        self.pending = Arc::new(pend);
        self.dirty = true;
    }

    /// The engine's paused list at `seq`: entries newer than it stay; the rest follow it.
    fn reconcile_paused(&mut self, seq: u64, text: &Text, list: &[PausedWire]) {
        let mut keep: Vec<Paused> = self
            .paused
            .iter()
            .filter(|p| p.seq > seq)
            .cloned()
            .collect();
        for w in list {
            let pid = self.proc_id(text, w.pid);
            if keep.iter().any(|p| p.handle.pid == pid) {
                continue;
            }
            // Same stop as the one we hold: keep its frames and timing.
            if let Ok(i) = self.paused.binary_search_by(|p| p.handle.pid.cmp(&pid)) {
                keep.push(self.paused[i].clone());
                continue;
            }
            if keep.len() >= MAX_PAUSED {
                self.stats.paused_dropped += 1;
                continue;
            }
            let bp = w.breakpoint.and_then(|(m, l)| {
                self.breakpoint_ids(text.get(m), l)
                    .next()
                    .map(|i| self.breakpoints[i].id)
            });
            let stop = Stop::from_paused(text, w);
            keep.push(Paused {
                handle: ProcessHandle {
                    link: self.link,
                    pid,
                },
                stop: Arc::new(stop),
                breakpoint: bp,
                timing: StopTiming {
                    t_hit_ns: w.t_hit_ns,
                    t_sent_ns: None,
                    popped_ns: 0,
                    model_ns: now_ns(),
                },
                frames: None,
                resuming: false,
                seq,
            });
        }
        keep.sort_by_key(|a| a.handle.pid);
        self.paused = Arc::new(keep);
        self.dirty = true;
    }

    // -----------------------------------------------------------------------------------
    // Snapshots

    /// A snapshot if anything changed since the last one.
    pub fn snapshot(&mut self) -> Option<DebugSnapshot> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        self.version += 1;
        self.stats.publishes += 1;
        Some(DebugSnapshot {
            version: self.version,
            link: self.link,
            state: self.state.clone(),
            breakpoints: self.breakpoints.clone(),
            paused: self.paused.clone(),
            stepping: self.stepping.clone(),
            pending: self.pending.clone(),
            files: self.files.clone(),
            modules: self.modules.clone(),
            nodes: self.nodes.clone(),
            stats: self.stats,
            last_error: self.last_error.clone(),
            features: if matches!(self.state, LinkState::Attached { .. }) {
                self.features
            } else {
                Features::NONE
            },
            beam: self.beam.clone(),
        })
    }

    /// The files of the breakpoints in module `m` (for the source check).
    pub fn files_of(&self, m: ModuleId) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Vec::new();
        for b in self.breakpoints.iter().filter(|b| b.module == m) {
            let p = &self.files[b.file.0 as usize];
            if !v.contains(p) {
                v.push(p.clone());
            }
        }
        v
    }

    /// Requests to send at shutdown: detach the engine if attached, so no process stays
    /// paused without an IDE.
    pub fn shutdown_request(&mut self) -> Option<Request> {
        if !self.connected() {
            return None;
        }
        Some(Request {
            link: self.link,
            kind: Kind::Detach,
            method: method::DEBUG_DETACH,
            payload: encode::empty(),
            timeout: REQ_TIMEOUT,
            source_module: None,
        })
    }
}

impl Stop {
    /// A stop without frames, from an INFO or PAUSED entry (its strings copied).
    pub fn from_paused(text: &Text, w: &PausedWire) -> Stop {
        let mut out = TextBuilder::default();
        let mut p = *w;
        p.pid.node = out.copy(text, w.pid.node);
        p.mfa.module = out.copy(text, w.mfa.module);
        p.mfa.function = out.copy(text, w.mfa.function);
        if let decode::StopReason::Other(r) = w.reason {
            p.reason = decode::StopReason::Other(out.copy(text, r));
        }
        p.breakpoint = w.breakpoint.map(|(m, l)| (out.copy(text, m), l));
        p.registered_name = w.registered_name.map(|r| out.copy(text, r));
        p.raise = w.raise.map(|mut r| {
            r.kind = r.kind.map(|k| out.copy(text, k));
            r.message = r.message.map(|m| out.copy(text, m));
            r.preview = out.copy(text, r.preview);
            r.caught_by = r.caught_by.map(|(mut m, l)| {
                m.module = out.copy(text, m.module);
                m.function = out.copy(text, m.function);
                (m, l)
            });
            r
        });
        Stop {
            text: out.finish(),
            paused: p,
            frames: decode::FrameSet::default(),
            t_sent_ns: None,
            truncated: false,
        }
    }
}

/// Builds a [`Text`] by copying spans of another one.
#[derive(Default)]
struct TextBuilder {
    buf: String,
}

impl TextBuilder {
    fn copy(&mut self, from: &Text, r: decode::TextRef) -> decode::TextRef {
        let s = from.get(r);
        let start = self.buf.len();
        self.buf.push_str(s);
        decode::TextRef::new(start as u32, s.len() as u32)
    }

    fn finish(self) -> Text {
        Text::from_string(self.buf)
    }
}
