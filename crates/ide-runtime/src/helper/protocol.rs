//! Runtime helper protocol (protocol 2, version 1): method numbers, error codes, request
//! encoding and typed response decoding. Schema: `docs/protocol/runtime-helper.md`;
//! decisions: ADR 0104.
//!
//! Responses that can be large (children, process rows, state) keep their [`TermTree`] and
//! expose rows that refer into it by [`AtomId`]/[`NodeId`], so decoding a 2,000-row process
//! list allocates a few buffers, not a string per field. Small, rare responses (node info,
//! applications, node list) are converted to owned values.

use std::fmt;
use std::time::Duration;

use super::term::{AtomId, DecodeError, EtfWriter, NodeId, Pid, Term, TermTree};
use crate::channel::{ChannelError, CloseReason, ErrorCode, RemoteError};

/// Application protocol ID announced in HELLO.
pub const PROTOCOL: u16 = 2;
/// Protocol (schema) version.
pub const PROTOCOL_VERSION: u16 = 1;
/// Capability bits: node monitor events.
pub const CAP_NODE_EVENTS: u64 = 1;
/// Capability bits: state snapshots.
pub const CAP_STATE: u64 = 2;
/// Capability bits: process metadata.
pub const CAP_PROCESSES: u64 = 4;
/// Capability bits: incremental refresh (CHILDREN `if_unchanged`, PROCESSES `delta`;
/// ADR 0292).
pub const CAP_INCREMENTAL: u64 = 8;
/// Capability bits: SOURCE (module and function source association; ADR 0295).
pub const CAP_SOURCE: u64 = 16;
/// Capability bits: STATE `path` and `offset` (lazy expansion; ADR 0294).
pub const CAP_STATE_PATH: u64 = 32;
/// Capability bits: DEBUG methods and events (the debug agent; OTP 29+ with `+D` only;
/// ADR 0525). The typed debug protocol is `ide-debug`'s (DBG-03); this crate only carries
/// the raw payloads ([`RuntimeClient::debug_request`](super::RuntimeClient::debug_request),
/// [`RuntimeSession::take_debug_events`](super::RuntimeSession::take_debug_events)).
pub const CAP_DEBUG: u64 = 64;
/// Capability bit: scratch-VM methods for the macro viewer (`MACRO_PREPARE`, `MACRO_EXPAND`;
/// ADR 0500). Only a VM started as a scratch VM sends it.
pub const CAP_SCRATCH: u64 = 128;
/// Capability bit: evaluate and trace in the running app (EVAL, EVAL_VALUE, EVAL_RELEASE,
/// TRACE_START, TRACE_STOP, TRACE_READ; C-20, ADR 0640). Every helper on OTP 27+ sends it
/// (trace sessions); the host sends the requests only for a trusted folder ([`super::live`]).
pub const CAP_LIVE: u64 = 256;
/// Capability bit: readable output's Logger handler (LOG_START, LOG_READ, LOG_STOP; O-01,
/// ADR 0797). Every helper sends it ([`super::log`]).
pub const CAP_LOG: u64 = 512;
/// Capability bit: the clause matcher (CLAUSE_MATCH; O-02, ADR 0858). Every helper sends
/// it ([`super::clause`]); it runs no code of the app.
pub const CAP_CLAUSE: u64 = 1024;
/// Incremental PROCESSES streams per session (`0..STREAMS`).
pub const STREAMS: u8 = 16;
/// How long the helper may take for a process-list refresh before it gives up itself.
pub const PROCESSES_DEFAULT_TIMEOUT: Duration = Duration::from_secs(6);
/// Environment variable prefix (`IRIDIS_RUNTIME_PORT`, `IRIDIS_RUNTIME_TOKEN`).
pub const ENV_PREFIX: &str = "IRIDIS_RUNTIME";

/// Request methods.
pub mod method {
    /// Identity of the VM (RT-01).
    pub const INFO: u16 = 0x0101;
    /// Running applications and their top supervisors.
    pub const APPLICATIONS: u16 = 0x0102;
    /// Children of one supervisor.
    pub const CHILDREN: u16 = 0x0103;
    /// Process metadata rows.
    pub const PROCESSES: u16 = 0x0104;
    /// `sys:get_state` snapshot.
    pub const STATE: u16 = 0x0105;
    /// Node list snapshot (RT-04).
    pub const NODES: u16 = 0x0106;
    /// Source association of modules and functions (spec §8.8.3).
    pub const SOURCE: u16 = 0x0107;
    /// Compile the macro viewer's expander into a scratch VM (`0x05xx`: scratch methods,
    /// capability bit 7; ADR 0500).
    pub const MACRO_PREPARE: u16 = 0x0501;
    /// One macro expansion in a scratch VM (ADR 0500).
    pub const MACRO_EXPAND: u16 = 0x0502;
    /// Evaluate Elixir in the VM at a file position (C-20; `0x0360..=0x036F`: live methods,
    /// capability bit 8, ADR 0640).
    pub const EVAL: u16 = 0x0360;
    /// A part (path, page) of a kept evaluation result.
    pub const EVAL_VALUE: u16 = 0x0361;
    /// Drop kept evaluation results.
    pub const EVAL_RELEASE: u16 = 0x0362;
    /// Start a bounded call trace.
    pub const TRACE_START: u16 = 0x0363;
    /// Stop a call trace.
    pub const TRACE_STOP: u16 = 0x0364;
    /// Read a call trace's changed entries (long poll).
    pub const TRACE_READ: u16 = 0x0365;
    /// Install readable output's Logger handler (O-01; `0x03E0..=0x03EF`: log methods,
    /// capability bit 9, ADR 0797).
    pub const LOG_START: u16 = 0x03E0;
    /// Records after a sequence number (long poll).
    pub const LOG_READ: u16 = 0x03E1;
    /// Remove the handler.
    pub const LOG_STOP: u16 = 0x03E2;
    /// First log method (the range is outside DEBUG's, ADR 0797).
    pub const LOG_FIRST: u16 = 0x03E0;
    /// Last log method.
    pub const LOG_LAST: u16 = 0x03EF;
    /// Which clause of a function failed for printed arguments, and why (O-02;
    /// `0x0400..=0x040F`: clause methods, capability bit 10, ADR 0858).
    pub const CLAUSE_MATCH: u16 = 0x0400;
    /// First clause method.
    pub const CLAUSE_FIRST: u16 = 0x0400;
    /// Last clause method.
    pub const CLAUSE_LAST: u16 = 0x040F;
    /// Event: a node connected.
    pub const EV_NODE_UP: u16 = 0x0201;
    /// Event: a node disconnected.
    pub const EV_NODE_DOWN: u16 = 0x0202;
    /// DEBUG request methods (ADR 0525): `DEBUG_FIRST..=DEBUG_LAST`.
    pub const DEBUG_FIRST: u16 = 0x0301;
    /// Last DEBUG request method.
    pub const DEBUG_LAST: u16 = 0x03FF;
    /// DEBUG events (STOPPED, RESUMED, ...): `EV_DEBUG_FIRST..=EV_DEBUG_LAST`.
    pub const EV_DEBUG_FIRST: u16 = 0x0401;
    /// Last DEBUG event.
    pub const EV_DEBUG_LAST: u16 = 0x04FF;
}

/// Application error codes (ERROR frames).
pub mod code {
    use crate::channel::ErrorCode;
    /// The process does not exist (dead PID, unregistered name).
    pub const NOT_FOUND: ErrorCode = ErrorCode(0x8001);
    /// The target does not support the operation (not a supervisor, not an OTP process).
    pub const NOT_SUPPORTED: ErrorCode = ErrorCode(0x8002);
    /// The target is beyond the tested scale; repeat with `confirm`.
    pub const TOO_LARGE: ErrorCode = ErrorCode(0x8003);
    /// The PID belongs to another node.
    pub const NOT_LOCAL: ErrorCode = ErrorCode(0x8004);
    /// Malformed parameters.
    pub const BAD_REQUEST: ErrorCode = ErrorCode(0x8005);
    /// A STATE `path`/`offset` no longer exists in the fresh snapshot.
    pub const STATE_CHANGED: ErrorCode = ErrorCode(0x8006);
    /// DEBUG: another debugger holds the node's `erl_debugger` slot (detail: `holder`).
    pub const DEBUGGER_BUSY: ErrorCode = ErrorCode(0x8007);
    /// DEBUG: the process is not paused.
    pub const NOT_PAUSED: ErrorCode = ErrorCode(0x8008);
}

// ---------------------------------------------------------------------------------------
// Errors

/// Why a runtime request failed.
#[derive(Debug)]
pub enum RuntimeError {
    /// The process is not (or no longer) alive, or the name is not registered.
    NotFound(String),
    /// The target does not support the request (not a supervisor, not an OTP behaviour).
    NotSupported(String),
    /// The target is beyond the fixture-tested scale (spec §8.8.2); repeat with `confirm`.
    TooLarge {
        /// Helper's explanation.
        message: String,
        /// Children count or memory in bytes.
        actual: u64,
        /// The limit it exceeded.
        limit: u64,
    },
    /// The PID belongs to another node; the helper never contacts other nodes.
    NotLocal(String),
    /// The helper could not decode the parameters (e.g. a PID of a node name the VM has
    /// never seen: the helper never creates atoms).
    BadRequest(String),
    /// The helper's own time limit expired (e.g. the 2 s `sys:get_state` timeout).
    Timeout(String),
    /// A lazy expansion's path or page no longer exists: the state changed since the
    /// snapshot it was taken from (ADR 0294).
    StateChanged(String),
    /// No answer within the host's deadline (CANCEL was sent).
    HostTimeout,
    /// Too many requests in flight; retry.
    Busy,
    /// The request was cancelled.
    Cancelled,
    /// The folder is not trusted (or its trust was revoked): nothing was sent (G9).
    Untrusted,
    /// The target VM is gone: the connection closed without detach (crash or kill) or was
    /// detached.
    TargetDown(CloseReason),
    /// The response did not decode.
    Decode(DecodeError),
    /// Another remote error.
    Remote(RemoteError),
    /// Another channel error.
    Channel(ChannelError),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuntimeError::NotFound(m)
            | RuntimeError::NotSupported(m)
            | RuntimeError::NotLocal(m)
            | RuntimeError::BadRequest(m)
            | RuntimeError::Timeout(m)
            | RuntimeError::StateChanged(m) => f.write_str(m),
            RuntimeError::TooLarge { message, .. } => f.write_str(message),
            RuntimeError::HostTimeout => f.write_str("the runtime helper did not answer in time"),
            RuntimeError::Busy => f.write_str("too many runtime requests in flight"),
            RuntimeError::Cancelled => f.write_str("cancelled"),
            RuntimeError::Untrusted => {
                f.write_str("this folder is not trusted: trust it to run code in the app")
            }
            RuntimeError::TargetDown(r) => write!(f, "the target VM is gone ({r:?})"),
            RuntimeError::Decode(e) => e.fmt(f),
            RuntimeError::Remote(e) => e.fmt(f),
            RuntimeError::Channel(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for RuntimeError {}

impl From<DecodeError> for RuntimeError {
    fn from(e: DecodeError) -> Self {
        RuntimeError::Decode(e)
    }
}

impl From<ChannelError> for RuntimeError {
    fn from(e: ChannelError) -> Self {
        match e {
            ChannelError::Remote(r) => remote(r),
            ChannelError::Timeout => RuntimeError::HostTimeout,
            ChannelError::Busy => RuntimeError::Busy,
            ChannelError::Closed(r) => RuntimeError::TargetDown(r),
            other => RuntimeError::Channel(other),
        }
    }
}

fn remote(r: RemoteError) -> RuntimeError {
    match r.code {
        code::NOT_FOUND => RuntimeError::NotFound(r.message),
        code::NOT_SUPPORTED => RuntimeError::NotSupported(r.message),
        code::NOT_LOCAL => RuntimeError::NotLocal(r.message),
        code::BAD_REQUEST => RuntimeError::BadRequest(r.message),
        code::STATE_CHANGED => RuntimeError::StateChanged(r.message),
        ErrorCode::TIMEOUT => RuntimeError::Timeout(r.message),
        ErrorCode::BUSY => RuntimeError::Busy,
        ErrorCode::CANCELLED => RuntimeError::Cancelled,
        code::TOO_LARGE => {
            let (mut actual, mut limit) = (0, 0);
            if let Ok(t) = TermTree::decode(&r.detail) {
                let get = |k| t.map_get(t.root(), k).and_then(|n| t.as_int(n));
                actual = get("count").or_else(|| get("memory")).unwrap_or(0) as u64;
                limit = get("limit").unwrap_or(0) as u64;
            }
            RuntimeError::TooLarge {
                message: r.message,
                actual,
                limit,
            }
        }
        _ => RuntimeError::Remote(r),
    }
}

// ---------------------------------------------------------------------------------------
// Targets and request parameters

/// A process outside any [`TermTree`]: node name plus PID numbers. Used to address
/// requests; build one from a decoded [`Pid`] with [`OwnedPid::from_tree`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OwnedPid {
    /// Node name.
    pub node: Box<str>,
    /// Process number.
    pub id: u32,
    /// Serial.
    pub serial: u32,
    /// Node incarnation.
    pub creation: u32,
}

impl OwnedPid {
    /// Copies `pid` out of `tree`.
    pub fn from_tree(tree: &TermTree, pid: Pid) -> OwnedPid {
        OwnedPid {
            node: tree.atom(pid.node).into(),
            id: pid.id,
            serial: pid.serial,
            creation: pid.creation,
        }
    }
}

impl fmt::Display for OwnedPid {
    /// `<0.ID.SERIAL>`, the way the local node prints its own PIDs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<0.{}.{}>", self.id, self.serial)
    }
}

/// What a request is about: a PID or a registered name (matched by text, never converted
/// to an atom by the helper).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A PID.
    Pid(OwnedPid),
    /// A locally registered name, e.g. `"Elixir.SampleBank.Supervisor"`.
    Name(Box<str>),
}

impl Target {
    /// A target for a registered name.
    pub fn name(n: &str) -> Target {
        Target::Name(n.into())
    }

    fn write(&self, w: &mut EtfWriter) {
        match self {
            Target::Pid(p) => {
                w.pid(&p.node, p.id, p.serial, p.creation);
            }
            Target::Name(n) => {
                w.tuple(2).atom("name").binary(n.as_bytes());
            }
        }
    }
}

/// Options for [`method::CHILDREN`].
#[derive(Clone, Copy, Debug)]
pub struct ChildrenOptions {
    /// Children per expansion (default 500).
    pub limit: u32,
    /// Refuse supervisors with more children than this unless `confirm` (default 10,000).
    pub max_children: u32,
    /// List even beyond `max_children`.
    pub confirm: bool,
    /// Helper-side call timeout (default 5 s).
    pub timeout: Duration,
}

impl Default for ChildrenOptions {
    fn default() -> Self {
        ChildrenOptions {
            limit: 500,
            max_children: 10_000,
            confirm: false,
            timeout: Duration::from_secs(5),
        }
    }
}

/// Which processes [`method::PROCESSES`] reports.
#[derive(Clone, Debug)]
pub enum ProcessSelection {
    /// Every process (bounded by the row limit; the rest is counted as omitted).
    All,
    /// These PIDs.
    Pids(Vec<OwnedPid>),
}

/// Options for [`method::PROCESSES`].
#[derive(Clone, Copy, Debug)]
pub struct ProcessOptions {
    /// Rows per refresh (default 2,000).
    pub limit: u32,
    /// Links and monitors listed per row (default 8; totals are always reported).
    pub refs_limit: u32,
    /// Byte budget for the response (default 1 MiB).
    pub budget: u32,
}

impl Default for ProcessOptions {
    fn default() -> Self {
        ProcessOptions {
            limit: 2_000,
            refs_limit: 8,
            budget: 1 << 20,
        }
    }
}

/// Options for [`method::STATE`]. Bounds default to spec §8.8.2.
#[derive(Clone, Copy, Debug)]
pub struct StateOptions {
    /// `sys:get_state` timeout (default 2 s).
    pub timeout: Duration,
    /// Term depth (default 8).
    pub depth: u32,
    /// Elements per collection (default 100).
    pub elements: u32,
    /// Bytes per binary (default 4 KiB).
    pub binary_bytes: u32,
    /// Response byte budget (default 1 MiB).
    pub budget: u32,
    /// Refuse processes using more memory than this unless `confirm` (default 64 MiB).
    pub max_memory: u64,
    /// Snapshot even beyond `max_memory`.
    pub confirm: bool,
    /// Explicit reveal: do not mask secret-named fields (G12). Off by default.
    pub unmask: bool,
}

impl Default for StateOptions {
    fn default() -> Self {
        StateOptions {
            timeout: Duration::from_secs(2),
            depth: 8,
            elements: 100,
            binary_bytes: 4096,
            budget: 1 << 20,
            max_memory: 64 << 20,
            confirm: false,
            unmask: false,
        }
    }
}

fn ms(d: Duration) -> i64 {
    d.as_millis().min(60_000) as i64
}

pub(crate) fn encode_empty() -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(0);
    w.finish()
}

pub(crate) fn encode_children(t: &Target, o: &ChildrenOptions, stamp: Option<u64>) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(5 + u32::from(stamp.is_some())).atom("target");
    t.write(&mut w);
    if let Some(s) = stamp {
        w.atom("if_unchanged").int(s.min(i64::MAX as u64) as i64);
    }
    w.atom("limit").int(o.limit as i64);
    w.atom("max_children").int(o.max_children as i64);
    w.atom("confirm").bool(o.confirm);
    w.atom("timeout").int(ms(o.timeout));
    w.finish()
}

/// An incremental PROCESSES stream position (ADR 0292): which stream, and the `base` of
/// the last answer the host applied on it (0: none yet, answer in full).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeltaBase {
    /// Stream, `0..STREAMS`; one per view that refreshes its own selection.
    pub stream: u8,
    /// [`ProcessList::base`] of the last applied answer on this stream, or 0.
    pub base: u64,
}

pub(crate) fn encode_processes(
    s: &ProcessSelection,
    o: &ProcessOptions,
    delta: Option<DeltaBase>,
) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(4 + u32::from(delta.is_some()));
    if let Some(d) = delta {
        w.atom("delta").map(2);
        w.atom("stream").int(i64::from(d.stream.min(STREAMS - 1)));
        w.atom("base").int(d.base.min(i64::MAX as u64) as i64);
    }
    w.atom("pids");
    match s {
        ProcessSelection::All => {
            w.atom("all");
        }
        ProcessSelection::Pids(pids) => {
            w.list(pids.len() as u32);
            for p in pids {
                w.pid(&p.node, p.id, p.serial, p.creation);
            }
            if !pids.is_empty() {
                w.nil();
            }
        }
    }
    w.atom("limit").int(o.limit as i64);
    w.atom("refs_limit").int(o.refs_limit as i64);
    w.atom("budget").int(o.budget as i64);
    w.finish()
}

/// One step of a lazy-expansion path into a state term (ADR 0294). The helper walks the
/// path in a fresh snapshot; atom keys are matched by text, never created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathStep {
    /// Element `i` (0-based) of a tuple or list.
    Elem(u32),
    /// The value under an atom key of a map (`text` without the leading `:`).
    AtomKey(Box<str>),
    /// The value under a binary key.
    BinKey(Box<[u8]>),
    /// The value under an integer key.
    IntKey(i64),
    /// The value at a position in the helper's map iteration order (keys of other types).
    KeyAt(u32),
}

impl PathStep {
    /// Writes the step as the helper reads it (`{elem, I}` or `{key, {Type, K}}`); the
    /// debugger's VALUE request uses the same steps (DBG-05).
    pub fn write(&self, w: &mut EtfWriter) {
        match self {
            PathStep::Elem(i) => {
                w.tuple(2).atom("elem").int(i64::from(*i));
            }
            PathStep::AtomKey(a) => {
                w.tuple(2)
                    .atom("key")
                    .tuple(2)
                    .atom("atom")
                    .binary(a.as_bytes());
            }
            PathStep::BinKey(b) => {
                w.tuple(2).atom("key").tuple(2).atom("bin").binary(b);
            }
            PathStep::IntKey(i) => {
                w.tuple(2).atom("key").tuple(2).atom("int").int(*i);
            }
            PathStep::KeyAt(i) => {
                w.tuple(2)
                    .atom("key")
                    .tuple(2)
                    .atom("pos")
                    .int(i64::from(*i));
            }
        }
    }
}

pub(crate) fn encode_state(t: &Target, o: &StateOptions) -> Vec<u8> {
    encode_state_at(t, o, &[], 0)
}

pub(crate) fn encode_state_at(
    t: &Target,
    o: &StateOptions,
    path: &[PathStep],
    offset: u64,
) -> Vec<u8> {
    let mut w = EtfWriter::new();
    let extra = u32::from(!path.is_empty()) + u32::from(offset > 0);
    w.map(9 + extra).atom("target");
    t.write(&mut w);
    if !path.is_empty() {
        w.atom("path").list(path.len() as u32);
        for step in path {
            step.write(&mut w);
        }
        w.nil();
    }
    if offset > 0 {
        w.atom("offset").int(offset.min(i64::MAX as u64) as i64);
    }
    w.atom("timeout").int(ms(o.timeout));
    w.atom("depth").int(o.depth as i64);
    w.atom("elems").int(o.elements as i64);
    w.atom("bin").int(o.binary_bytes as i64);
    w.atom("budget").int(o.budget as i64);
    w.atom("max_memory")
        .int(o.max_memory.min(i64::MAX as u64) as i64);
    w.atom("confirm").bool(o.confirm);
    w.atom("unmask").bool(o.unmask);
    w.finish()
}

// ---------------------------------------------------------------------------------------
// Decoding helpers

pub(crate) const SHAPE: fn(&'static str) -> DecodeError = DecodeError::Shape;

pub(crate) fn field(t: &TermTree, map: NodeId, key: &'static str) -> Result<NodeId, DecodeError> {
    t.map_get(map, key).ok_or(SHAPE(key))
}

pub(crate) fn uint(t: &TermTree, n: NodeId, what: &'static str) -> Result<u64, DecodeError> {
    match t.get(n) {
        Term::Int(i) if i >= 0 => Ok(i as u64),
        // Counters such as reductions can exceed i64 only in theory; saturate.
        Term::BigInt {
            negative: false, ..
        } => Ok(u64::MAX),
        _ => Err(SHAPE(what)),
    }
}

pub(crate) fn text(t: &TermTree, n: NodeId) -> String {
    match t.get(n) {
        Term::Binary { bytes, .. } => String::from_utf8_lossy(bytes).into_owned(),
        Term::Atom(a) => t.atom(a).to_owned(),
        _ => String::new(),
    }
}

fn opt_atom(t: &TermTree, n: NodeId) -> Option<AtomId> {
    t.as_atom_id(n).filter(|a| t.atom(*a) != "undefined")
}

pub(crate) fn boolean(t: &TermTree, n: NodeId) -> bool {
    t.as_atom(n) == Some("true")
}

/// `{M, F, A}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mfa {
    /// Module.
    pub module: AtomId,
    /// Function.
    pub function: AtomId,
    /// Arity.
    pub arity: u8,
}

fn mfa(t: &TermTree, n: NodeId) -> Option<Mfa> {
    match t.tuple(n) {
        [m, f, a] => Some(Mfa {
            module: t.as_atom_id(*m)?,
            function: t.as_atom_id(*f)?,
            arity: t.as_int(*a)?.clamp(0, 255) as u8,
        }),
        _ => None,
    }
}

/// OTP behaviour of a process, as detected by the helper without contacting it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behaviour {
    /// `gen_server` (also Elixir `GenServer`, `Agent`, `DynamicSupervisor` internals).
    GenServer,
    /// `gen_statem`.
    GenStatem,
    /// `gen_event`.
    GenEvent,
    /// `supervisor` (Erlang or Elixir supervisors, `DynamicSupervisor`, `Registry`, ...).
    Supervisor,
}

impl Behaviour {
    fn from_atom(a: &str) -> Option<Behaviour> {
        match a {
            "gen_server" => Some(Behaviour::GenServer),
            "gen_statem" => Some(Behaviour::GenStatem),
            "gen_event" => Some(Behaviour::GenEvent),
            "supervisor" => Some(Behaviour::Supervisor),
            _ => None,
        }
    }

    /// Erlang module name of the behaviour.
    pub fn name(self) -> &'static str {
        match self {
            Behaviour::GenServer => "gen_server",
            Behaviour::GenStatem => "gen_statem",
            Behaviour::GenEvent => "gen_event",
            Behaviour::Supervisor => "supervisor",
        }
    }
}

// ---------------------------------------------------------------------------------------
// INFO

/// Distribution state of the VM (spec §8.8.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Distribution {
    /// Unnamed VM: "distribution disabled".
    Disabled,
    /// Named VM.
    Enabled {
        /// `static` (named at start) or `dynamic` (started by `net_kernel:start/2`).
        started: String,
        /// `shortnames` or `longnames`, if known.
        name_domain: Option<String>,
    },
}

/// Identity of the target VM (RT-01).
#[derive(Clone, Debug)]
pub struct NodeInfo {
    /// Response schema version.
    pub schema: u32,
    /// Helper version.
    pub helper_vsn: String,
    /// `node()` (`nonode@nohost` when unnamed).
    pub node: String,
    /// Distribution state.
    pub distribution: Distribution,
    /// OTP release, e.g. `"27"`.
    pub otp_release: String,
    /// ERTS version.
    pub erts_vsn: String,
    /// Elixir version, if Elixir is loaded.
    pub elixir_vsn: Option<String>,
    /// VM uptime.
    pub uptime: Duration,
    /// OS process ID of the VM.
    pub os_pid: String,
    /// Live processes.
    pub process_count: u64,
    /// Process limit.
    pub process_limit: u64,
}

pub(crate) fn decode_info(payload: &[u8]) -> Result<NodeInfo, DecodeError> {
    let t = TermTree::decode(payload)?;
    let r = t.root();
    let alive = boolean(&t, field(&t, r, "alive")?);
    let dist = field(&t, r, "dist")?;
    let distribution = if alive {
        Distribution::Enabled {
            started: t
                .map_get(dist, "started")
                .map(|n| text(&t, n))
                .unwrap_or_default(),
            name_domain: t.map_get(dist, "name_domain").map(|n| text(&t, n)),
        }
    } else {
        Distribution::Disabled
    };
    let elixir = field(&t, r, "elixir_vsn")?;
    Ok(NodeInfo {
        schema: uint(&t, field(&t, r, "schema")?, "schema")? as u32,
        helper_vsn: text(&t, field(&t, r, "helper_vsn")?),
        node: text(&t, field(&t, r, "node")?),
        distribution,
        otp_release: text(&t, field(&t, r, "otp_release")?),
        erts_vsn: text(&t, field(&t, r, "erts_vsn")?),
        elixir_vsn: t
            .as_binary(elixir)
            .map(|b| String::from_utf8_lossy(b).into_owned()),
        uptime: Duration::from_millis(uint(&t, field(&t, r, "uptime_ms")?, "uptime_ms")?),
        os_pid: text(&t, field(&t, r, "os_pid")?),
        process_count: uint(&t, field(&t, r, "process_count")?, "process_count")?,
        process_limit: uint(&t, field(&t, r, "process_limit")?, "process_limit")?,
    })
}

// ---------------------------------------------------------------------------------------
// APPLICATIONS

/// One running application.
#[derive(Clone, Debug)]
pub struct Application {
    /// Application name.
    pub name: String,
    /// Description from its `.app` file.
    pub description: String,
    /// Version.
    pub vsn: String,
    /// Top supervisor (`None` for library applications).
    pub top_supervisor: Option<OwnedPid>,
    /// Registered name of the top supervisor (`Elixir.MyApp.Supervisor`), if it has one.
    pub top_name: Option<String>,
}

/// Running applications.
#[derive(Clone, Debug)]
pub struct Applications {
    /// In `application:which_applications/0` order (most recently started first).
    pub apps: Vec<Application>,
    /// Applications beyond the limit.
    pub omitted: u64,
}

pub(crate) fn decode_applications(payload: &[u8]) -> Result<Applications, DecodeError> {
    let t = TermTree::decode(payload)?;
    let r = t.root();
    let mut apps = Vec::new();
    for &row in t.list(field(&t, r, "apps")?) {
        let elems = t.tuple(row);
        let [name, desc, vsn, top, ..] = elems else {
            return Err(SHAPE("app row"));
        };
        apps.push(Application {
            name: text(&t, *name),
            description: text(&t, *desc),
            vsn: text(&t, *vsn),
            top_supervisor: t.as_pid(*top).map(|p| OwnedPid::from_tree(&t, p)),
            top_name: elems
                .get(4)
                .and_then(|n| opt_atom(&t, *n))
                .map(|a| t.atom(a).to_owned()),
        });
    }
    Ok(Applications {
        apps,
        omitted: uint(&t, field(&t, r, "omitted")?, "omitted")?,
    })
}

// ---------------------------------------------------------------------------------------
// CHILDREN

/// A child's process, as `which_children` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildProcess {
    /// Running.
    Pid(Pid),
    /// Not running (temporary child that exited, or not started).
    Undefined,
    /// Being restarted.
    Restarting,
}

/// Worker or supervisor, from the child spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildType {
    /// `worker`.
    Worker,
    /// `supervisor`.
    Supervisor,
}

/// One child of a supervisor.
#[derive(Clone, Copy, Debug)]
pub struct ChildRow {
    /// The child ID term (bounded; `undefined` for dynamic children).
    pub id: NodeId,
    /// The child's process.
    pub process: ChildProcess,
    /// Child spec type.
    pub child_type: ChildType,
    /// Modules from the child spec (`dynamic` or a list of atoms; bounded).
    pub modules: NodeId,
    /// Registered name of the child process.
    pub name: Option<AtomId>,
    /// The child process is a supervisor (can be expanded).
    pub is_supervisor: bool,
}

/// One supervisor expansion (RT-02).
#[derive(Clone, Debug)]
pub struct Children {
    tree: TermTree,
    /// Children in `which_children` order.
    pub rows: Vec<ChildRow>,
    /// Total children.
    pub total: u64,
    /// Children beyond the limit (shown as "N more", never silently dropped).
    pub omitted: u64,
    /// The supervisor's reductions once it settled after answering: pass it back with
    /// [`RuntimeClient::children_if_changed`](super::RuntimeClient::children_if_changed)
    /// to skip an unchanged supervisor (ADR 0292). `None` from helpers without
    /// [`CAP_INCREMENTAL`].
    pub stamp: Option<u64>,
    /// The supervisor (also when the target was a name).
    pub pid: Option<Pid>,
}

/// Answer to an incremental supervisor expansion (ADR 0292).
#[derive(Clone, Debug)]
pub enum ChildrenUpdate {
    /// The supervisor has not run since the stamp: its children are as last listed. It was
    /// not called.
    Unchanged {
        /// The same stamp.
        stamp: u64,
    },
    /// The supervisor ran: the full, fresh expansion (with a new stamp).
    Changed(Children),
}

pub(crate) fn decode_children_update(payload: &[u8]) -> Result<ChildrenUpdate, DecodeError> {
    let tree = TermTree::decode(payload)?;
    let r = tree.root();
    if tree
        .map_get(r, "unchanged")
        .is_some_and(|n| boolean(&tree, n))
    {
        let stamp = uint(&tree, field(&tree, r, "stamp")?, "stamp")?;
        return Ok(ChildrenUpdate::Unchanged { stamp });
    }
    Ok(ChildrenUpdate::Changed(children_from(tree)?))
}

impl Children {
    /// Decodes a CHILDREN response payload.
    pub fn decode(payload: &[u8]) -> Result<Children, DecodeError> {
        decode_children(payload)
    }

    /// The tree the rows refer into.
    pub fn tree(&self) -> &TermTree {
        &self.tree
    }

    /// Text of an atom of this response.
    pub fn atom(&self, a: AtomId) -> &str {
        self.tree.atom(a)
    }

    /// A request target for `row`'s process, if it is running.
    pub fn target(&self, row: &ChildRow) -> Option<Target> {
        match row.process {
            ChildProcess::Pid(p) => Some(Target::Pid(OwnedPid::from_tree(&self.tree, p))),
            _ => None,
        }
    }
}

pub(crate) fn decode_children(payload: &[u8]) -> Result<Children, DecodeError> {
    children_from(TermTree::decode(payload)?)
}

fn children_from(tree: TermTree) -> Result<Children, DecodeError> {
    let t = &tree;
    let r = t.root();
    let list = t.list(field(t, r, "children")?);
    let mut rows = Vec::with_capacity(list.len());
    for &row in list {
        // Rows may grow at the end in later helpers (ADR 0104).
        let [id, child, ty, modules, name, sup, ..] = t.tuple(row) else {
            return Err(SHAPE("child row"));
        };
        let process = match (t.as_pid(*child), t.as_atom(*child)) {
            (Some(p), _) => ChildProcess::Pid(p),
            (_, Some("restarting")) => ChildProcess::Restarting,
            _ => ChildProcess::Undefined,
        };
        rows.push(ChildRow {
            id: *id,
            process,
            child_type: if t.as_atom(*ty) == Some("supervisor") {
                ChildType::Supervisor
            } else {
                ChildType::Worker
            },
            modules: *modules,
            name: opt_atom(t, *name),
            is_supervisor: boolean(t, *sup),
        });
    }
    let total = uint(t, field(t, r, "total")?, "total")?;
    let omitted = uint(t, field(t, r, "omitted")?, "omitted")?;
    let stamp = match t.map_get(r, "stamp") {
        Some(n) => Some(uint(t, n, "stamp")?),
        None => None,
    };
    let pid = t.map_get(r, "pid").and_then(|n| t.as_pid(n));
    Ok(Children {
        tree,
        rows,
        total,
        omitted,
        stamp,
        pid,
    })
}

// ---------------------------------------------------------------------------------------
// PROCESSES

/// Process status from `process_info(Pid, status)`, plus the helper's own outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessStatus {
    /// `running`.
    Running,
    /// `runnable`.
    Runnable,
    /// `waiting`.
    Waiting,
    /// `exiting`.
    Exiting,
    /// `garbage_collecting`.
    GarbageCollecting,
    /// `suspended`.
    Suspended,
    /// The process is not alive ("process not found").
    Dead,
    /// The PID belongs to another node (never contacted).
    NotLocal,
    /// A status this version does not know.
    Other,
}

impl ProcessStatus {
    fn from_atom(a: &str) -> ProcessStatus {
        match a {
            "running" => ProcessStatus::Running,
            "runnable" => ProcessStatus::Runnable,
            "waiting" => ProcessStatus::Waiting,
            "exiting" => ProcessStatus::Exiting,
            "garbage_collecting" => ProcessStatus::GarbageCollecting,
            "suspended" => ProcessStatus::Suspended,
            "dead" => ProcessStatus::Dead,
            "not_local" => ProcessStatus::NotLocal,
            _ => ProcessStatus::Other,
        }
    }
}

/// A link or monitor target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcRef {
    /// A process.
    Pid(Pid),
    /// Something else (a port, `{Name, Node}`), as a term node.
    Term(NodeId),
}

/// One row of the process list (RT-02, W1). Atoms resolve through [`ProcessList::atom`].
#[derive(Clone, Copy, Debug)]
pub struct ProcessRow {
    /// The process.
    pub pid: Pid,
    /// Status (or `Dead` / `NotLocal`; then every other field is empty).
    pub status: ProcessStatus,
    /// Registered name.
    pub name: Option<AtomId>,
    /// Current function.
    pub current: Option<Mfa>,
    /// Initial call (`proc_lib`'s `$initial_call` when present: the user's module).
    pub initial: Option<Mfa>,
    /// Message queue length.
    pub message_queue_len: u64,
    /// Memory in bytes.
    pub memory: u64,
    /// Reductions.
    pub reductions: u64,
    /// Total links.
    pub links: u32,
    /// Total monitors.
    pub monitors: u32,
    links_at: (u32, u32),
    monitors_at: (u32, u32),
    /// First ancestor (`$ancestors`): the parent PID, or a registered name as a term.
    pub parent: Option<ProcRef>,
    /// Detected OTP behaviour.
    pub behaviour: Option<Behaviour>,
}

/// Process metadata for one refresh.
///
/// For an incremental request ([`RuntimeClient::processes_delta`](super::RuntimeClient::processes_delta))
/// with `delta` set, `rows` holds only the processes that changed or are new since `base`;
/// `same` rows are unchanged on the host and `gone` were dropped from the selection (exited,
/// or now beyond the limit or budget). Without `delta`, `rows` is the full selection.
#[derive(Clone, Debug)]
pub struct ProcessList {
    tree: TermTree,
    refs: Vec<ProcRef>,
    /// Rows, in `erlang:processes()` order (or request order).
    pub rows: Vec<ProcessRow>,
    /// Processes selected.
    pub total: u64,
    /// Processes beyond the row limit or byte budget (not on the host after applying this).
    pub omitted: u64,
    /// `rows` is relative to the request's base (incremental answer).
    pub delta: bool,
    /// The base an incremental answer is relative to (the request's).
    pub from_base: u64,
    /// Base of this answer, for the next request on the stream (0: not incremental).
    pub base: u64,
    /// Rows the host already has unchanged (incremental answers only).
    pub same: u64,
    /// Processes the host had that this answer drops (incremental answers only).
    pub gone: Vec<Pid>,
}

impl ProcessList {
    /// Decodes a PROCESSES response payload.
    pub fn decode(payload: &[u8]) -> Result<ProcessList, DecodeError> {
        decode_processes(payload)
    }

    /// The tree the rows refer into.
    pub fn tree(&self) -> &TermTree {
        &self.tree
    }

    /// Text of an atom of this response.
    pub fn atom(&self, a: AtomId) -> &str {
        self.tree.atom(a)
    }

    /// The first links of `row` (at most the request's `refs_limit`).
    pub fn links(&self, row: &ProcessRow) -> &[ProcRef] {
        &self.refs[row.links_at.0 as usize..(row.links_at.0 + row.links_at.1) as usize]
    }

    /// The first monitors of `row`.
    pub fn monitors(&self, row: &ProcessRow) -> &[ProcRef] {
        &self.refs[row.monitors_at.0 as usize..(row.monitors_at.0 + row.monitors_at.1) as usize]
    }

    /// A request target for `row`.
    pub fn target(&self, row: &ProcessRow) -> Target {
        Target::Pid(OwnedPid::from_tree(&self.tree, row.pid))
    }

    /// The row for `pid`, if present (linear).
    pub fn find(&self, pid: Pid) -> Option<&ProcessRow> {
        self.rows.iter().find(|r| r.pid == pid)
    }
}

fn proc_ref(t: &TermTree, n: NodeId) -> ProcRef {
    match t.as_pid(n) {
        Some(p) => ProcRef::Pid(p),
        None => ProcRef::Term(n),
    }
}

pub(crate) fn decode_processes(payload: &[u8]) -> Result<ProcessList, DecodeError> {
    let tree = TermTree::decode(payload)?;
    let t = &tree;
    let r = t.root();
    let list = t.list(field(t, r, "rows")?);
    let mut rows = Vec::with_capacity(list.len());
    let mut refs = Vec::with_capacity(list.len() * 4);
    for &row in list {
        let elems = t.tuple(row);
        let pid = elems
            .first()
            .and_then(|n| t.as_pid(*n))
            .ok_or(SHAPE("row pid"))?;
        let mut out = ProcessRow {
            pid,
            status: ProcessStatus::Dead,
            name: None,
            current: None,
            initial: None,
            message_queue_len: 0,
            memory: 0,
            reductions: 0,
            links: 0,
            monitors: 0,
            links_at: (0, 0),
            monitors_at: (0, 0),
            parent: None,
            behaviour: None,
        };
        match elems {
            [_, status] => {
                out.status = ProcessStatus::from_atom(t.as_atom(*status).unwrap_or(""));
            }
            [
                _,
                name,
                cur,
                init,
                status,
                mq,
                mem,
                reds,
                nl,
                links,
                nm,
                mons,
                parent,
                beh,
                ..,
            ] => {
                out.status = ProcessStatus::from_atom(t.as_atom(*status).unwrap_or(""));
                out.name = opt_atom(t, *name);
                out.current = mfa(t, *cur);
                out.initial = mfa(t, *init);
                out.message_queue_len = uint(t, *mq, "message_queue_len")?;
                out.memory = uint(t, *mem, "memory")?;
                out.reductions = uint(t, *reds, "reductions")?;
                out.links = uint(t, *nl, "links")?.min(u32::MAX as u64) as u32;
                out.monitors = uint(t, *nm, "monitors")?.min(u32::MAX as u64) as u32;
                let start = refs.len() as u32;
                refs.extend(t.list(*links).iter().map(|n| proc_ref(t, *n)));
                out.links_at = (start, refs.len() as u32 - start);
                let start = refs.len() as u32;
                refs.extend(t.list(*mons).iter().map(|n| proc_ref(t, *n)));
                out.monitors_at = (start, refs.len() as u32 - start);
                out.parent = match t.as_atom(*parent) {
                    Some("undefined") => None,
                    _ => Some(proc_ref(t, *parent)),
                };
                out.behaviour = t.as_atom(*beh).and_then(Behaviour::from_atom);
            }
            _ => return Err(SHAPE("process row")),
        }
        rows.push(out);
    }
    let total = uint(t, field(t, r, "total")?, "total")?;
    let omitted = uint(t, field(t, r, "omitted")?, "omitted")?;
    let opt = |k| match t.map_get(r, k) {
        Some(n) => uint(t, n, k),
        None => Ok(0),
    };
    let delta = t.map_get(r, "delta").is_some_and(|n| boolean(t, n));
    let base = opt("base")?;
    let from_base = opt("from")?;
    let same = opt("same")?;
    let gone = match t.map_get(r, "gone") {
        Some(n) => t.list(n).iter().filter_map(|n| t.as_pid(*n)).collect(),
        None => Vec::new(),
    };
    Ok(ProcessList {
        tree,
        refs,
        rows,
        total,
        omitted,
        delta,
        from_base,
        base,
        same,
        gone,
    })
}

// ---------------------------------------------------------------------------------------
// STATE

/// One bounded `sys:get_state` snapshot (RT-03). Local, explicit, never logged or persisted
/// (its `Debug` impl prints no contents).
#[derive(Clone, Debug)]
pub struct StateSnapshot {
    tree: TermTree,
    /// Root of the state term.
    pub state: NodeId,
    /// The process.
    pub pid: Pid,
    /// Detected behaviour.
    pub behaviour: Behaviour,
    /// The callback module (from the initial call), if known.
    pub module: Option<AtomId>,
    /// Some part was cut by the bounds (also flagged on the frame).
    pub truncated: bool,
    /// Values masked as secrets.
    pub masked: u32,
    /// Process memory at the time of the snapshot.
    pub memory: u64,
    /// Time the `sys:get_state` call took inside the VM.
    pub elapsed: Duration,
    /// For a page (`offset` > 0): elements of the collection after this page.
    pub remaining: u64,
}

impl StateSnapshot {
    /// Decodes a STATE response payload.
    pub fn decode(payload: &[u8]) -> Result<StateSnapshot, DecodeError> {
        decode_state(payload)
    }

    /// The bounded term tree; the state is at [`StateSnapshot::state`].
    pub fn tree(&self) -> &TermTree {
        &self.tree
    }

    /// Text of an atom of this snapshot.
    pub fn atom(&self, a: AtomId) -> &str {
        self.tree.atom(a)
    }
}

/// A bounded value that is not a process state: a debugger variable or evaluation result
/// (DBG-05, ADR 0577), shown with the same [`TermView`](super::inspect::TermView). It
/// shares the tree it was decoded with (an EVALUATE answer holds several results).
#[derive(Clone, Debug)]
pub struct TermPart {
    tree: std::sync::Arc<TermTree>,
    root: NodeId,
    /// Some part was cut by the bounds.
    pub truncated: bool,
    /// Values masked as secrets.
    pub masked: u32,
    /// For a page: elements of the collection after it.
    pub remaining: u64,
}

impl TermPart {
    /// The part of `tree` that a `#{value, truncated, masked, remaining}` map at `map`
    /// describes (`remaining` and `truncated` may be absent).
    pub fn from_map(tree: std::sync::Arc<TermTree>, map: NodeId) -> Result<TermPart, DecodeError> {
        let t = &*tree;
        let root = field(t, map, "value")?;
        let truncated = t.map_get(map, "truncated").is_some_and(|n| boolean(t, n));
        let masked = match t.map_get(map, "masked") {
            Some(n) => uint(t, n, "masked")?.min(u64::from(u32::MAX)) as u32,
            None => 0,
        };
        let remaining = match t.map_get(map, "remaining") {
            Some(n) => uint(t, n, "remaining")?,
            None => 0,
        };
        Ok(TermPart {
            tree,
            root,
            truncated,
            masked,
            remaining,
        })
    }

    /// Decodes a payload whose root is such a map (a VALUE answer).
    pub fn decode(payload: &[u8]) -> Result<TermPart, DecodeError> {
        let tree = std::sync::Arc::new(TermTree::decode(payload)?);
        let root = tree.root();
        TermPart::from_map(tree, root)
    }

    /// The term tree; the value is at [`TermPart::root`].
    pub fn tree(&self) -> &TermTree {
        &self.tree
    }

    /// The value's node.
    pub fn root(&self) -> NodeId {
        self.root
    }
}

pub(crate) fn decode_state(payload: &[u8]) -> Result<StateSnapshot, DecodeError> {
    let tree = TermTree::decode(payload)?;
    let t = &tree;
    let r = t.root();
    let pid = t.as_pid(field(t, r, "pid")?).ok_or(SHAPE("pid"))?;
    let behaviour = t
        .as_atom(field(t, r, "behaviour")?)
        .and_then(Behaviour::from_atom)
        .ok_or(SHAPE("behaviour"))?;
    let module = opt_atom(t, field(t, r, "module")?);
    let state = field(t, r, "state")?;
    let truncated = boolean(t, field(t, r, "truncated")?);
    let masked = uint(t, field(t, r, "masked")?, "masked")? as u32;
    let memory = uint(t, field(t, r, "memory")?, "memory")?;
    let elapsed = Duration::from_micros(uint(t, field(t, r, "elapsed_us")?, "elapsed_us")?);
    let remaining = match t.map_get(r, "remaining") {
        Some(n) => uint(t, n, "remaining")?,
        None => 0,
    };
    Ok(StateSnapshot {
        remaining,
        tree,
        state,
        pid,
        behaviour,
        module,
        truncated,
        masked,
        memory,
        elapsed,
    })
}

// ---------------------------------------------------------------------------------------
// SOURCE

/// Whether the VM runs the code on disk (`code:module_status/1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStatus {
    /// Loaded, and the object file on disk is the one loaded.
    Loaded,
    /// Loaded, but the object file on disk differs: the module was recompiled and the VM
    /// still runs the older code.
    Modified,
    /// Loaded, but its object file is gone.
    Removed,
    /// No module of that name is loaded.
    NotLoaded,
    /// Not reported.
    Unknown,
}

/// Where a loaded module's object code comes from (`code:which/1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectCode {
    /// A `.beam` file.
    File(String),
    /// Preloaded into the runtime system (`erlang`, `init`, ...): no file.
    Preloaded,
    /// Cover-compiled.
    CoverCompiled,
    /// Not known (not loaded, or loaded from memory).
    None,
}

/// Source association of one module (spec §8.8.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSource {
    /// The module name as requested (`Elixir.MyApp.Worker`).
    pub module: String,
    /// Load status.
    pub status: LoadStatus,
    /// Object code.
    pub object: ObjectCode,
    /// Compiled source path from the module's compile info (absolute as the compiler saw it).
    pub source: Option<String>,
    /// Object file modification time, seconds since the Unix epoch.
    pub object_mtime: Option<i64>,
    /// Line of the module definition (documentation chunk), if known.
    pub line: Option<u32>,
}

/// Source line of one function, from the module's documentation chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionSource {
    /// Module name.
    pub module: String,
    /// Function name.
    pub function: String,
    /// Arity.
    pub arity: u8,
    /// Line, if the docs chunk has the function (Elixir: every public function; not private
    /// ones; Erlang modules only when compiled with docs). `None` also when not loaded.
    pub line: Option<u32>,
}

/// Answer to [`method::SOURCE`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceInfo {
    /// In request order.
    pub modules: Vec<ModuleSource>,
    /// In request order.
    pub functions: Vec<FunctionSource>,
}

/// Most modules and functions one SOURCE request may name.
pub const SOURCE_LIMIT: usize = 64;

pub(crate) fn encode_source(modules: &[&str], functions: &[(&str, &str, u8)]) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(2)
        .atom("modules")
        .list(modules.len().min(SOURCE_LIMIT) as u32);
    for m in modules.iter().take(SOURCE_LIMIT) {
        w.binary(m.as_bytes());
    }
    if !modules.is_empty() {
        w.nil();
    }
    w.atom("functions")
        .list(functions.len().min(SOURCE_LIMIT) as u32);
    for (m, f, a) in functions.iter().take(SOURCE_LIMIT) {
        w.tuple(3)
            .binary(m.as_bytes())
            .binary(f.as_bytes())
            .int(i64::from(*a));
    }
    if !functions.is_empty() {
        w.nil();
    }
    w.finish()
}

fn line_of(t: &TermTree, n: NodeId) -> Option<u32> {
    t.as_int(n)
        .filter(|l| *l > 0)
        .map(|l| l.min(u32::MAX as i64) as u32)
}

pub(crate) fn decode_source(payload: &[u8]) -> Result<SourceInfo, DecodeError> {
    let t = TermTree::decode(payload)?;
    let r = t.root();
    let mut out = SourceInfo::default();
    for &row in t.list(field(&t, r, "modules")?) {
        let [name, status, which, source, mtime, line, ..] = t.tuple(row) else {
            return Err(SHAPE("module row"));
        };
        let status = match t.as_atom(*status) {
            Some("loaded") => LoadStatus::Loaded,
            Some("modified") => LoadStatus::Modified,
            Some("removed") => LoadStatus::Removed,
            Some("not_loaded") => LoadStatus::NotLoaded,
            _ => LoadStatus::Unknown,
        };
        let object = match (t.get(*which), t.as_atom(*which)) {
            (Term::Binary { .. }, _) => ObjectCode::File(text(&t, *which)),
            (_, Some("preloaded")) => ObjectCode::Preloaded,
            (_, Some("cover_compiled")) => ObjectCode::CoverCompiled,
            _ => ObjectCode::None,
        };
        out.modules.push(ModuleSource {
            module: text(&t, *name),
            status,
            object,
            source: t
                .as_binary(*source)
                .map(|b| String::from_utf8_lossy(b).into_owned()),
            object_mtime: t.as_int(*mtime),
            line: line_of(&t, *line),
        });
    }
    for &row in t.list(field(&t, r, "functions")?) {
        let [m, f, a, line, ..] = t.tuple(row) else {
            return Err(SHAPE("function row"));
        };
        out.functions.push(FunctionSource {
            module: text(&t, *m),
            function: text(&t, *f),
            arity: t.as_int(*a).unwrap_or(0).clamp(0, 255) as u8,
            line: line_of(&t, *line),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// NODES

/// Visible or hidden connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerKind {
    /// `nodes(visible)`.
    Visible,
    /// `nodes(hidden)`.
    Hidden,
}

/// The node list snapshot (spec §8.8.4).
#[derive(Clone, Debug)]
pub struct NodeSnapshot {
    /// `node()`.
    pub node: String,
    /// Whether distribution is running.
    pub alive: bool,
    /// Connected peers.
    pub peers: Vec<(String, PeerKind)>,
    /// Peers beyond the limit.
    pub omitted: u64,
}

pub(crate) fn decode_nodes(payload: &[u8]) -> Result<NodeSnapshot, DecodeError> {
    let t = TermTree::decode(payload)?;
    let r = t.root();
    let mut peers = Vec::new();
    for (key, kind) in [("visible", PeerKind::Visible), ("hidden", PeerKind::Hidden)] {
        for &n in t.list(field(&t, r, key)?) {
            peers.push((text(&t, n), kind));
        }
    }
    Ok(NodeSnapshot {
        node: text(&t, field(&t, r, "node")?),
        alive: boolean(&t, field(&t, r, "alive")?),
        peers,
        omitted: uint(&t, field(&t, r, "omitted")?, "omitted")?,
    })
}

/// A node up/down event from the helper's `net_kernel` subscription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeEvent {
    /// Peer name.
    pub peer: String,
    /// Visible or hidden.
    pub kind: PeerKind,
    /// `true` for nodeup.
    pub up: bool,
    /// The nodedown reason, rendered (connectivity was lost; not a crash report).
    pub reason: Option<String>,
}

pub(crate) fn decode_node_event(payload: &[u8]) -> Result<NodeEvent, DecodeError> {
    let t = TermTree::decode(payload)?;
    let e = t.tuple(t.root());
    let (up, peer, kind, reason) = match e {
        [tag, peer, kind, ..] if t.as_atom(*tag) == Some("node_up") => (true, peer, kind, None),
        [tag, peer, kind, reason, ..] if t.as_atom(*tag) == Some("node_down") => {
            (false, peer, kind, Some(*reason))
        }
        _ => return Err(SHAPE("node event")),
    };
    Ok(NodeEvent {
        peer: text(&t, *peer),
        kind: if t.as_atom(*kind) == Some("hidden") {
            PeerKind::Hidden
        } else {
            PeerKind::Visible
        },
        up,
        reason: reason.map(|r| match t.as_atom(r) {
            Some(a) => a.to_owned(),
            None => String::from("other"),
        }),
    })
}
