//! Bounded decoding of DEBUG answers and events (ADR 0531).
//!
//! Every payload is checked against [`Limits`] before and while it is decoded:
//!
//! - a payload above [`Limits::max_payload`] is refused without being parsed
//!   ([`DecodeError::TooLarge`]);
//! - the ETF parser itself never recurses deeper than
//!   [`MAX_DECODE_DEPTH`](ide_runtime::helper::term::MAX_DECODE_DEPTH) and never reserves
//!   more than the input could hold, so garbage fails with [`DecodeError::Etf`];
//! - a term of the wrong shape (a required key missing, a wrong type) fails with
//!   [`DecodeError::Shape`];
//! - inside the bounds, collections and strings beyond the limits are cut, counted and the
//!   result marked `truncated`: a decoded message never holds more than the limits allow,
//!   whatever the helper sent.
//!
//! Strings of one message live in one [`Text`] arena and are referenced by [`TextRef`]
//! spans, so decoding a stop allocates a handful of buffers regardless of its size. Unknown
//! keys are ignored (the schema is additive, ADR 0104).

use std::fmt;

use std::sync::Arc;

use ide_runtime::helper::{NodeId, Term, TermPart, TermTree};

use crate::wire::{HitCount, HitMode, StepKind};

pub mod beam;
pub use beam::RaiseInfo;

/// What one decoded message may hold at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest payload decoded at all (bytes). Default 4 MiB, twice the channel's default
    /// maximum payload.
    pub max_payload: usize,
    /// Frames kept per stop or FRAMES answer (default 256; the engine sends ≤ 64).
    pub max_frames: usize,
    /// Variables kept per frame (default 256; the engine sends ≤ 64).
    pub max_vars: usize,
    /// Bytes kept per string (default 8 KiB; previews are ≤ 480 bytes + `...`).
    pub max_text: usize,
    /// Bytes of all strings of one message (default 1 MiB).
    pub max_total_text: usize,
    /// Elements kept per other list: breakpoints, paused processes, pending loads, pids,
    /// functions (default 4,096, the engine's breakpoint limit).
    pub max_list: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_payload: 4 * 1024 * 1024,
            max_frames: 256,
            max_vars: 256,
            max_text: 8 * 1024,
            max_total_text: 1024 * 1024,
            max_list: 4096,
        }
    }
}

/// Why a payload did not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The payload is larger than [`Limits::max_payload`]; it was not parsed.
    TooLarge {
        /// Payload length.
        len: usize,
        /// The limit.
        max: usize,
    },
    /// Not valid ETF (or an unsupported tag, or nested too deep).
    Etf(ide_runtime::helper::DecodeError),
    /// Valid ETF of the wrong shape: the named key or element is missing or mistyped.
    Shape(&'static str),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::TooLarge { len, max } => {
                write!(
                    f,
                    "debug payload of {len} bytes exceeds the {max}-byte limit"
                )
            }
            DecodeError::Etf(e) => e.fmt(f),
            DecodeError::Shape(what) => write!(f, "unexpected debug payload: {what}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A span of a message's [`Text`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextRef {
    start: u32,
    len: u32,
}

impl TextRef {
    pub(crate) fn new(start: u32, len: u32) -> TextRef {
        TextRef { start, len }
    }

    /// Whether the string is empty.
    pub fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// The strings of one decoded message, in one buffer.
#[derive(Clone, Debug, Default)]
pub struct Text {
    buf: String,
}

impl Text {
    pub(crate) fn from_string(buf: String) -> Text {
        Text { buf }
    }

    /// The string at `r` (empty for a span of another message that does not fit).
    pub fn get(&self, r: TextRef) -> &str {
        let (s, e) = (r.start as usize, r.start as usize + r.len as usize);
        self.buf.get(s..e).unwrap_or("")
    }

    /// Bytes held.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Whether no text is held.
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

/// A pid as the wire names it; the node is text of the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WirePid {
    /// Node name.
    pub node: TextRef,
    /// Process number.
    pub id: u32,
    /// Serial.
    pub serial: u32,
    /// Node incarnation.
    pub creation: u32,
}

/// `{Module, Function, Arity}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mfa {
    /// Module atom text (`Elixir.Shop.Catalog`).
    pub module: TextRef,
    /// Function atom text (`-get_product!/1-fun-0-` for funs).
    pub function: TextRef,
    /// Arity.
    pub arity: u8,
}

/// Where a variable's value lives in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// X register.
    X(u32),
    /// Stack slot.
    Y(u32),
    /// A literal the compiler propagated.
    Literal,
    /// A shape this version does not know.
    Unknown,
}

/// One variable of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Var {
    /// The Elixir name (`conn`, `_params`, `&1`).
    pub name: TextRef,
    /// The preview (`inspect` output, ≤ 480 bytes + `...` from the engine).
    pub value: TextRef,
    /// Where it lives.
    pub slot: Slot,
    /// How many earlier versions of the name the frame has.
    pub rebound: u32,
    /// A macro's hygienic variable (DBG-05): the macro module that introduced it
    /// (`Elixir.MyMacros`); two variables of one name are then different variables.
    pub macro_module: Option<TextRef>,
    /// Previews of the earlier versions, newest first, as
    /// [`FrameSet::history_of`] spans (at most 8; DBG-05).
    pub history: (u32, u32),
    /// A pipeline stage's value (DBG-06): the engine's temporary (`|>2`), not a variable
    /// of the source.
    pub stage: Option<Stage>,
}

/// Which value of a pipeline a [`Var`] is (DBG-06, ADR 0871).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    /// 0: the pipeline's first value (its head, when that is not a plain variable);
    /// 1..=`count`: the value each stage returned.
    pub index: u16,
    /// The pipeline's number of stages.
    pub count: u16,
    /// The stage's line.
    pub line: Option<u32>,
    /// The line of the pipeline's head: the pipeline's identity in the frame.
    pub head: Option<u32>,
    /// The stage's function as compiled (`Enum.map`, `normalize`, `fn`, `case`; `value`
    /// for a head that is no call).
    pub label: TextRef,
}

/// The macro whose code holds a breakpoint's line (DBG-06, ADR 0876).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacroCall {
    /// The macro's module (`Elixir.Phoenix.Router`).
    pub macro_module: TextRef,
    /// The line of the macro call.
    pub line: Option<u32>,
}

/// A function a macro defined (`use Phoenix.Controller`'s `action/2`; DBG-05): the macro
/// and the line of its call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generated {
    /// The macro's module.
    pub macro_module: TextRef,
    /// The line of the macro call in the frame's file.
    pub line: Option<u32>,
    /// With `location: :keep`: the macro's own file and line.
    pub file: Option<TextRef>,
    /// That file's line.
    pub file_line: Option<u32>,
}

/// One stack frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The engine's frame number (for FRAMES).
    pub no: u32,
    /// Function.
    pub mfa: Mfa,
    /// Line, when the frame has one.
    pub line: Option<u32>,
    /// Compiled source path, when known.
    pub file: Option<TextRef>,
    /// The frame's variables as `vars[start..end]` of its [`FrameSet`], when they were
    /// asked for (the top frame of a stop; the frame of a FRAMES answer).
    pub vars: Option<(u32, u32)>,
    /// The function was defined by a macro (DBG-05).
    pub generated: Option<Generated>,
}

/// Frames with their variables.
#[derive(Clone, Debug, Default)]
pub struct FrameSet {
    /// Frames, top first (at most [`Limits::max_frames`]).
    pub frames: Vec<Frame>,
    /// Variables of the frames that have them.
    pub vars: Vec<Var>,
    /// Frames the engine or the host left out.
    pub omitted: u64,
    /// Variables may be incomplete (line-only table, or a read failed).
    pub approximate: bool,
    /// Previews of earlier versions of rebound variables ([`Var::history`]).
    pub history: Vec<TextRef>,
}

impl FrameSet {
    /// The variables of `f`.
    pub fn vars_of(&self, f: &Frame) -> &[Var] {
        match f.vars {
            Some((s, e)) => self.vars.get(s as usize..e as usize).unwrap_or(&[]),
            None => &[],
        }
    }

    /// Previews of `v`'s earlier versions, newest first.
    pub fn history_of(&self, v: &Var) -> &[TextRef] {
        let (s, e) = v.history;
        self.history.get(s as usize..e as usize).unwrap_or(&[])
    }
}

/// Why a process is paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// A line breakpoint.
    Breakpoint,
    /// A step ended here ([`PausedWire::step`] says which; DBG-04).
    Step,
    /// Where an instrumented module raises, before the exception exists
    /// ([`PausedWire::raise`] says what; DBG-07). It can only continue.
    Raise,
    /// A reason this version does not know.
    Other(TextRef),
}

/// The step a stop ended (DBG-04).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepInfo {
    /// Over, into, out or run to.
    pub kind: StepKind,
    /// The process whose step into continued in this one ("continued in process X"):
    /// this process works for it (handles its GenServer call, runs its Agent or Task fun).
    pub from: Option<WirePid>,
    /// `os:system_time(nanosecond)` when the engine took the step request.
    pub t_step_ns: Option<i64>,
}

/// A process running a step, as INFO lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SteppingWire {
    /// The process.
    pub pid: WirePid,
    /// The step.
    pub kind: StepKind,
}

/// A paused process as INFO, PAUSED and STOPPED describe it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PausedWire {
    /// The process.
    pub pid: WirePid,
    /// Where it stopped.
    pub mfa: Mfa,
    /// The line it stopped at.
    pub line: Option<u32>,
    /// Why.
    pub reason: StopReason,
    /// `os:system_time(nanosecond)` when the guard received the hit.
    pub t_hit_ns: Option<i64>,
    /// The breakpoint that stopped it: module and requested line.
    pub breakpoint: Option<(TextRef, u32)>,
    /// Its registered name.
    pub registered_name: Option<TextRef>,
    /// What the process was started as (proc_lib's `'$initial_call'`, else the VM's).
    pub initial_call: Option<Mfa>,
    /// Its mailbox length at the stop.
    pub message_queue_len: u64,
    /// The step this stop ended ([`StopReason::Step`]).
    pub step: Option<StepInfo>,
    /// The exception about to be raised ([`StopReason::Raise`]; DBG-07).
    pub raise: Option<RaiseInfo>,
    /// The breakpoint's condition failed: the process stopped with this message instead
    /// of skipping the hit (DBG-05; ADR 0574).
    pub condition_error: Option<TextRef>,
}

/// A STOPPED event: the paused process with its frames and the top frame's variables.
#[derive(Clone, Debug)]
pub struct Stop {
    /// Strings.
    pub text: Text,
    /// The process and where it stopped.
    pub paused: PausedWire,
    /// Frames, the top one with variables.
    pub frames: FrameSet,
    /// `os:system_time(nanosecond)` when the engine sent the event.
    pub t_sent_ns: Option<i64>,
    /// The host's limits cut something.
    pub truncated: bool,
}

/// A breakpoint's resolution status (docs/debug-protocol.md `Breakpoint.status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Breakable at the requested line.
    Verified,
    /// Moved to the next breakable line of the same function.
    Moved,
    /// Not breakable; see the reason.
    Unverified,
    /// Waiting for old code to finish (`old_code_in_use`).
    Pending,
    /// Not resolved yet.
    Unresolved,
    /// A status this version does not know.
    Unknown,
}

impl Status {
    fn from_atom(a: &str) -> Status {
        match a {
            "verified" => Status::Verified,
            "moved" => Status::Moved,
            "unverified" => Status::Unverified,
            "pending" => Status::Pending,
            "unresolved" => Status::Unresolved,
            _ => Status::Unknown,
        }
    }

    /// Whether the line is armed (verified or moved).
    pub fn is_armed(self) -> bool {
        matches!(self, Status::Verified | Status::Moved)
    }
}

/// A breakpoint's scope as the engine reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireScope {
    /// Every process.
    Any,
    /// One process.
    Pid(WirePid),
    /// A registered name.
    Name(TextRef),
    /// One GenServer handling a message that matches `pattern` (DBG-07).
    Message {
        /// The server.
        target: WireTarget,
        /// The pattern's source.
        pattern: TextRef,
    },
}

/// The server of a [`WireScope::Message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireTarget {
    /// One process.
    Pid(WirePid),
    /// A registered name.
    Name(TextRef),
}

/// A breakpoint as the engine reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BreakpointWire {
    /// Module atom text.
    pub module: TextRef,
    /// The line asked for.
    pub requested_line: u32,
    /// The resolved line.
    pub line: Option<u32>,
    /// Status.
    pub status: Status,
    /// Why not verified (an atom of the protocol's list).
    pub reason: Option<TextRef>,
    /// Functions that have the line, `(name, arity)`.
    pub functions: Vec<(TextRef, u8)>,
    /// Scope.
    pub scope: WireScope,
    /// Hits so far.
    pub hits: u64,
    /// BREAKPOINT_SET only: the agent's time for the request (µs).
    pub set_us: Option<u64>,
    /// Options and their counters (DBG-05).
    pub options: OptionsWire,
    /// The resolved line is only in code a macro generated (DBG-06).
    pub generated: Option<MacroCall>,
}

/// A breakpoint's options as the engine holds them, with their counters (DBG-05).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OptionsWire {
    /// The condition's source.
    pub condition: Option<TextRef>,
    /// The log message's source.
    pub log: Option<TextRef>,
    /// The hit count.
    pub hit_count: Option<HitCount>,
    /// Hits counted (those whose condition held).
    pub count: u64,
    /// Condition or log errors so far.
    pub errors: u64,
    /// The latest error's message.
    pub last_error: Option<TextRef>,
    /// Messages logged.
    pub logged: u64,
    /// Messages dropped by the engine's rate limit.
    pub log_dropped: u64,
}

/// One BREAKPOINT_SET answer or BREAKPOINT_RESOLVED event.
#[derive(Clone, Debug)]
pub struct BreakpointMsg {
    /// Strings.
    pub text: Text,
    /// The breakpoint.
    pub bp: BreakpointWire,
}

/// A module whose load or restore waits for old code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingWire {
    /// Module.
    pub module: TextRef,
    /// `instrument` (else `restore`).
    pub instrument: bool,
    /// Processes still in the old code (at most 16 listed by the engine).
    pub pids: Vec<WirePid>,
}

/// An INSTRUMENT_PENDING event.
#[derive(Clone, Debug)]
pub struct PendingMsg {
    /// Strings.
    pub text: Text,
    /// The module and processes.
    pub pending: PendingWire,
}

/// The DEBUG_INFO answer (also the attach).
#[derive(Clone, Debug)]
pub struct Info {
    /// Strings.
    pub text: Text,
    /// Engine schema.
    pub schema: i64,
    /// The VM's OTP release.
    pub otp_release: TextRef,
    /// The engine's features (`None`: it sent no list, a schema 1 engine before ADR 0550).
    pub features: Option<crate::features::Features>,
    /// The guard process (the node's registered `erl_debugger`).
    pub guard: Option<WirePid>,
    /// Breakpoints.
    pub breakpoints: Vec<BreakpointWire>,
    /// Pending loads.
    pub pending: Vec<PendingWire>,
    /// Paused processes.
    pub paused: Vec<PausedWire>,
    /// Processes running a step (DBG-04; empty from older engines).
    pub stepping: Vec<SteppingWire>,
    /// Breakpoint hits that stopped a process.
    pub hits: u64,
    /// Hits that did not match a breakpoint's scope.
    pub filtered: u64,
    /// The host's limits cut something.
    pub truncated: bool,
}

/// A PAUSED answer.
#[derive(Clone, Debug)]
pub struct PausedList {
    /// Strings.
    pub text: Text,
    /// Paused processes.
    pub paused: Vec<PausedWire>,
}

/// A BREAKPOINT_LIST answer.
#[derive(Clone, Debug)]
pub struct BreakpointList {
    /// Strings.
    pub text: Text,
    /// Breakpoints.
    pub breakpoints: Vec<BreakpointWire>,
}

/// A FRAMES answer.
#[derive(Clone, Debug)]
pub struct FramesMsg {
    /// Strings.
    pub text: Text,
    /// The frames; the asked frame has variables.
    pub frames: FrameSet,
    /// The host's limits cut something.
    pub truncated: bool,
}

/// One expression's result in an EVALUATE answer (DBG-05).
#[derive(Clone, Debug)]
pub struct EvalResult {
    /// The engine's result id (for [`ValueTarget::Result`](crate::wire::ValueTarget)); 0
    /// when the engine kept nothing.
    pub id: u64,
    /// The expression, as sent.
    pub expr: Box<str>,
    /// Time the evaluation took in the VM (µs).
    pub us: u64,
    /// The value or the error.
    pub outcome: EvalOutcome,
}

/// A value or an error.
#[derive(Clone, Debug)]
pub enum EvalOutcome {
    /// The value: an `inspect` preview and a bounded, masked copy for a
    /// [`TermView`](ide_runtime::helper::inspect::TermView).
    Value {
        /// Preview (masked; at most 4 KiB).
        preview: Box<str>,
        /// The bounded value.
        value: TermPart,
    },
    /// The error: `syntax`, `compile`, `error`, `exit`, `throw`, `timeout`, `unreadable`
    /// or `crashed`, and the message (masked).
    Error {
        /// Kind.
        kind: Box<str>,
        /// Message.
        message: Box<str>,
    },
}

/// An EVALUATE answer: the results in the order of the expressions.
#[derive(Clone, Debug)]
pub struct EvalMsg {
    /// Results.
    pub results: Vec<EvalResult>,
}

/// A LOG event: a log point's message (DBG-05).
#[derive(Clone, Debug)]
pub struct LogMsg {
    /// Strings.
    pub text: Text,
    /// The breakpoint: module and requested line.
    pub module: TextRef,
    /// Requested line.
    pub line: u32,
    /// The process that hit it.
    pub pid: WirePid,
    /// The message (masked).
    pub message: TextRef,
    /// `os:system_time(nanosecond)` at the hit.
    pub t_ns: Option<i64>,
}

/// A BREAKPOINT_ERROR event: a condition or log message failed (DBG-05).
#[derive(Clone, Debug)]
pub struct BpErrorMsg {
    /// Strings.
    pub text: Text,
    /// The breakpoint: module and requested line.
    pub module: TextRef,
    /// Requested line.
    pub line: u32,
    /// The process that hit it.
    pub pid: WirePid,
    /// `condition` or `log`.
    pub log: bool,
    /// The message (masked).
    pub message: TextRef,
    /// Errors of the breakpoint so far.
    pub errors: u64,
}

/// What restoring a module did (BREAKPOINT_CLEAR's `restored`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restored {
    /// The disk code is back.
    Yes,
    /// Other breakpoints remain in the module, or it was not instrumented.
    No,
    /// Old code still runs; the restore waits.
    Pending,
}

/// A BREAKPOINT_CLEAR answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cleared {
    /// A breakpoint was there.
    pub cleared: bool,
    /// What happened to the module.
    pub restored: Restored,
}

/// A RESUMED, PROCESS_EXITED or STEP_ENDED event, or a CONTINUE answer.
#[derive(Clone, Debug)]
pub struct PidMsg {
    /// Strings.
    pub text: Text,
    /// The process.
    pub pid: WirePid,
    /// RESUMED's reason (`continue`, `step`), PROCESS_EXITED's (bounded, rendered short) or
    /// STEP_ENDED's (`cancelled`).
    pub reason: Option<TextRef>,
    /// RESUMED for a step: which one.
    pub step: Option<StepKind>,
}

/// A STEP or RUN_TO answer (DBG-04).
#[derive(Clone, Debug)]
pub struct StepMsg {
    /// Strings.
    pub text: Text,
    /// The process.
    pub pid: WirePid,
    /// The step.
    pub kind: StepKind,
    /// RUN_TO: the target line's resolution ([`Status::Unverified`]: nothing to run to,
    /// the process stays paused).
    pub status: Option<Status>,
    /// RUN_TO: the line it runs to.
    pub line: Option<u32>,
    /// RUN_TO: why the line is not breakable.
    pub reason: Option<TextRef>,
    /// Temporary lines the step armed.
    pub lines: u64,
    /// Lines it follows into other processes.
    pub follow: u64,
    /// Modules instrumented on the way.
    pub instrumented: Vec<TextRef>,
}

/// A STEP_CONTINUED event (DBG-04): `pid`'s step into went on in `to`, which stopped.
#[derive(Clone, Debug)]
pub struct ContinuedMsg {
    /// Strings.
    pub text: Text,
    /// The stepping process.
    pub pid: WirePid,
    /// The process the step continued in.
    pub to: WirePid,
    /// Where `to` stopped.
    pub mfa: Option<Mfa>,
    /// Line.
    pub line: Option<u32>,
}

/// A DEBUG_DETACH answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detached {
    /// Processes resumed.
    pub resumed: u64,
    /// Modules restored from disk.
    pub restored: u64,
    /// Modules whose restore waits for old code.
    pub pending: u64,
    /// Their names (`Elixir.Shop.Worker`; at most [`Limits::max_list`], each cut to
    /// [`Limits::max_text`]): they stay instrumented until the processes that still run
    /// their original code leave it (ADR 1310).
    pub left: Vec<Box<str>>,
}

// ---------------------------------------------------------------------------------------
// Entry points

/// Decodes a STOPPED event.
pub fn stopped(payload: &[u8], lim: &Limits) -> Result<Stop, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let paused = d.paused(r)?;
    let mut frames = FrameSet::default();
    if let Some(f) = t.map_get(r, "frames") {
        d.frames(f, &mut frames)?;
    }
    frames.omitted += d.u64_or(r, "frames_omitted", 0);
    frames.approximate |= d.bool_or(r, "approximate", false);
    let t_sent_ns = d.i64_opt(r, "t_sent");
    Ok(Stop {
        paused,
        frames,
        t_sent_ns,
        truncated: d.truncated,
        text: d.text,
    })
}

/// Decodes a FRAMES answer.
pub fn frames(payload: &[u8], lim: &Limits) -> Result<FramesMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let mut frames = FrameSet::default();
    let f = t.map_get(r, "frames").ok_or(DecodeError::Shape("frames"))?;
    d.frames(f, &mut frames)?;
    frames.omitted += d.u64_or(r, "omitted", 0);
    frames.approximate |= d.bool_or(r, "approximate", false);
    Ok(FramesMsg {
        frames,
        truncated: d.truncated,
        text: d.text,
    })
}

/// Decodes a BREAKPOINT_SET answer or a BREAKPOINT_RESOLVED event.
pub fn breakpoint(payload: &[u8], lim: &Limits) -> Result<BreakpointMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let mut d = Ctx::new(&t, lim);
    let bp = d.breakpoint(t.root())?;
    Ok(BreakpointMsg { bp, text: d.text })
}

/// Decodes a BREAKPOINT_LIST answer.
pub fn breakpoint_list(payload: &[u8], lim: &Limits) -> Result<BreakpointList, DecodeError> {
    let t = tree(payload, lim)?;
    let mut d = Ctx::new(&t, lim);
    let l = t
        .map_get(t.root(), "breakpoints")
        .ok_or(DecodeError::Shape("breakpoints"))?;
    let breakpoints = d.list(l, |d, n| d.breakpoint(n))?;
    Ok(BreakpointList {
        breakpoints,
        text: d.text,
    })
}

/// Decodes a PAUSED answer.
pub fn paused_list(payload: &[u8], lim: &Limits) -> Result<PausedList, DecodeError> {
    let t = tree(payload, lim)?;
    let mut d = Ctx::new(&t, lim);
    let l = t
        .map_get(t.root(), "paused")
        .ok_or(DecodeError::Shape("paused"))?;
    let paused = d.list(l, |d, n| d.paused(n))?;
    Ok(PausedList {
        paused,
        text: d.text,
    })
}

/// Decodes a DEBUG_INFO answer.
pub fn info(payload: &[u8], lim: &Limits) -> Result<Info, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let schema = t
        .map_get(r, "schema")
        .and_then(|n| t.as_int(n))
        .ok_or(DecodeError::Shape("schema"))?;
    let otp_release = match t.map_get(r, "otp_release") {
        Some(n) => d.string(n),
        None => TextRef::default(),
    };
    let guard = t.map_get(r, "guard").and_then(|n| d.pid(n));
    let features = t.map_get(r, "features").map(|l| {
        let names = t.list(l);
        crate::features::Features::from_names(
            names[..names.len().min(lim.max_list)]
                .iter()
                .filter_map(|n| t.as_atom(*n)),
        )
    });
    let breakpoints = match t.map_get(r, "breakpoints") {
        Some(l) => d.list(l, |d, n| d.breakpoint(n))?,
        None => Vec::new(),
    };
    let pending = match t.map_get(r, "pending") {
        Some(l) => d.list(l, |d, n| d.pending(n))?,
        None => Vec::new(),
    };
    let paused = match t.map_get(r, "paused") {
        Some(l) => d.list(l, |d, n| d.paused(n))?,
        None => Vec::new(),
    };
    let stepping = match t.map_get(r, "stepping") {
        Some(l) => d.list(l, |d, n| d.stepping(n))?,
        None => Vec::new(),
    };
    Ok(Info {
        schema,
        otp_release,
        features,
        guard,
        breakpoints,
        pending,
        paused,
        stepping,
        hits: d.u64_or(r, "hits", 0),
        filtered: d.u64_or(r, "filtered", 0),
        truncated: d.truncated,
        text: d.text,
    })
}

/// Decodes a RESUMED or PROCESS_EXITED event, or a CONTINUE answer.
pub fn pid_msg(payload: &[u8], lim: &Limits) -> Result<PidMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let reason = t.map_get(r, "reason").map(|n| d.short(n));
    let step = t
        .map_get(r, "step")
        .and_then(|n| t.as_atom(n))
        .and_then(StepKind::from_name);
    Ok(PidMsg {
        pid,
        reason,
        step,
        text: d.text,
    })
}

/// Decodes a STEP or RUN_TO answer.
pub fn step(payload: &[u8], lim: &Limits) -> Result<StepMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let kind = t
        .map_get(r, "kind")
        .and_then(|n| t.as_atom(n))
        .and_then(StepKind::from_name)
        .ok_or(DecodeError::Shape("kind"))?;
    let status = t
        .map_get(r, "status")
        .and_then(|n| t.as_atom(n))
        .map(Status::from_atom);
    let reason = t
        .map_get(r, "reason")
        .and_then(|n| t.as_atom(n))
        .filter(|a| *a != "undefined")
        .map(|a| d.push(a.as_bytes()));
    let instrumented = match t.map_get(r, "instrumented") {
        Some(l) if matches!(t.get(l), Term::List { .. }) => {
            let elems = t.list(l);
            let keep = elems.len().min(lim.max_list);
            let mut v = Vec::with_capacity(keep.min(16));
            for &e in &elems[..keep] {
                if let Some(a) = t.as_atom(e) {
                    v.push(d.push(a.as_bytes()));
                }
            }
            v
        }
        _ => Vec::new(),
    };
    Ok(StepMsg {
        pid,
        kind,
        status,
        line: d.line(r, "line"),
        reason,
        lines: d.u64_or(r, "lines", 0),
        follow: d.u64_or(r, "follow", 0),
        instrumented,
        text: d.text,
    })
}

/// Decodes a STEP_CONTINUED event.
pub fn continued(payload: &[u8], lim: &Limits) -> Result<ContinuedMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let to = t
        .map_get(r, "to")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("to"))?;
    let mfa = t.map_get(r, "mfa").and_then(|n| d.mfa(n));
    Ok(ContinuedMsg {
        pid,
        to,
        mfa,
        line: d.line(r, "line"),
        text: d.text,
    })
}

/// Decodes an INSTRUMENT_PENDING event.
pub fn pending(payload: &[u8], lim: &Limits) -> Result<PendingMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let mut d = Ctx::new(&t, lim);
    let pending = d.pending(t.root())?;
    Ok(PendingMsg {
        pending,
        text: d.text,
    })
}

/// Decodes a BREAKPOINT_CLEAR answer.
pub fn cleared(payload: &[u8], lim: &Limits) -> Result<Cleared, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let cleared = t.map_get(r, "cleared").and_then(|n| t.as_atom(n)) == Some("true");
    let restored = match t.map_get(r, "restored").and_then(|n| t.as_atom(n)) {
        Some("true") => Restored::Yes,
        Some("pending") => Restored::Pending,
        _ => Restored::No,
    };
    Ok(Cleared { cleared, restored })
}

/// Decodes a DEBUG_DETACH answer.
pub fn detached(payload: &[u8], lim: &Limits) -> Result<Detached, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let count = |k| t.map_get(r, k).map_or(0, |n| t.list(n).len() as u64);
    let left = t.map_get(r, "pending").map_or_else(Vec::new, |n| {
        t.list(n)
            .iter()
            .take(lim.max_list)
            .filter_map(|m| t.as_atom(*m))
            .map(|m| lossy(m.as_bytes(), lim.max_text))
            .collect()
    });
    Ok(Detached {
        resumed: t
            .map_get(r, "resumed")
            .and_then(|n| t.as_int(n))
            .map_or(0, |i| i.max(0) as u64),
        restored: count("restored"),
        pending: count("pending"),
        left,
    })
}

/// Decodes an EVALUATE answer.
pub fn evaluated(payload: &[u8], lim: &Limits) -> Result<EvalMsg, DecodeError> {
    let t = Arc::new(tree(payload, lim)?);
    let r = t.root();
    let l = t
        .map_get(r, "results")
        .ok_or(DecodeError::Shape("results"))?;
    if !matches!(t.get(l), Term::List { .. }) {
        return Err(DecodeError::Shape("results is not a list"));
    }
    let elems = t.list(l);
    let keep = elems.len().min(lim.max_list);
    let mut results = Vec::with_capacity(keep);
    for &e in &elems[..keep] {
        if !matches!(t.get(e), Term::Map { .. }) {
            return Err(DecodeError::Shape("result is not a map"));
        }
        let text = |k: &str| -> Box<str> {
            match t.map_get(e, k).map(|n| t.get(n)) {
                Some(Term::Binary { bytes, .. }) => lossy(bytes, lim.max_text),
                Some(Term::Atom(a)) => t.atom(a).into(),
                _ => "".into(),
            }
        };
        let int = |k: &str| {
            t.map_get(e, k)
                .and_then(|n| t.as_int(n))
                .map_or(0, |i| i.max(0) as u64)
        };
        let ok = t.map_get(e, "ok").and_then(|n| t.as_atom(n)) == Some("true");
        let outcome = if ok {
            let value = TermPart::from_map(t.clone(), e).map_err(DecodeError::Etf)?;
            EvalOutcome::Value {
                preview: text("preview"),
                value,
            }
        } else {
            EvalOutcome::Error {
                kind: text("kind"),
                message: text("message"),
            }
        };
        results.push(EvalResult {
            id: if ok { int("id") } else { 0 },
            expr: text("expr"),
            us: int("us"),
            outcome,
        });
    }
    Ok(EvalMsg { results })
}

/// Decodes a VALUE answer: a bounded, masked part for a
/// [`TermView`](ide_runtime::helper::inspect::TermView).
pub fn value(payload: &[u8], lim: &Limits) -> Result<TermPart, DecodeError> {
    let t = Arc::new(tree(payload, lim)?);
    let r = t.root();
    TermPart::from_map(t, r).map_err(DecodeError::Etf)
}

/// Decodes a DEBUG_OPTIONS answer: whether evaluation is on.
pub fn options(payload: &[u8], lim: &Limits) -> Result<bool, DecodeError> {
    let t = tree(payload, lim)?;
    Ok(t.map_get(t.root(), "evaluate").and_then(|n| t.as_atom(n)) == Some("true"))
}

/// Decodes a LOG event.
pub fn log(payload: &[u8], lim: &Limits) -> Result<LogMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let (module, line, pid) = d.bp_event(r)?;
    let message = match t.map_get(r, "text") {
        Some(n) => d.string(n),
        None => TextRef::default(),
    };
    Ok(LogMsg {
        module,
        line,
        pid,
        message,
        t_ns: d.i64_opt(r, "t"),
        text: d.text,
    })
}

/// Decodes a BREAKPOINT_ERROR event.
pub fn bp_error(payload: &[u8], lim: &Limits) -> Result<BpErrorMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let (module, line, pid) = d.bp_event(r)?;
    let message = match t.map_get(r, "message") {
        Some(n) => d.string(n),
        None => TextRef::default(),
    };
    Ok(BpErrorMsg {
        module,
        line,
        pid,
        log: t.map_get(r, "kind").and_then(|n| t.as_atom(n)) == Some("log"),
        message,
        errors: d.u64_or(r, "errors", 0),
        text: d.text,
    })
}

fn lossy(bytes: &[u8], max: usize) -> Box<str> {
    let s = String::from_utf8_lossy(bytes);
    let mut cut = s.len().min(max);
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s[..cut].into()
}

/// The holder pid in a DEBUGGER_BUSY error's detail, as `(node, id, serial, creation)`.
pub fn busy_holder(detail: &[u8], lim: &Limits) -> Option<(String, u32, u32, u32)> {
    let t = tree(detail, lim).ok()?;
    let n = t.map_get(t.root(), "holder")?;
    let p = t.as_pid(n)?;
    Some((t.atom(p.node).to_owned(), p.id, p.serial, p.creation))
}

// ---------------------------------------------------------------------------------------
// Internals

fn tree(payload: &[u8], lim: &Limits) -> Result<TermTree, DecodeError> {
    if payload.len() > lim.max_payload {
        return Err(DecodeError::TooLarge {
            len: payload.len(),
            max: lim.max_payload,
        });
    }
    let t = TermTree::decode(payload).map_err(DecodeError::Etf)?;
    if !matches!(t.get(t.root()), Term::Map { .. }) {
        return Err(DecodeError::Shape("payload is not a map"));
    }
    Ok(t)
}

struct Ctx<'a> {
    t: &'a TermTree,
    lim: &'a Limits,
    text: Text,
    truncated: bool,
}

impl<'a> Ctx<'a> {
    fn new(t: &'a TermTree, lim: &'a Limits) -> Ctx<'a> {
        Ctx {
            t,
            lim,
            text: Text::default(),
            truncated: false,
        }
    }

    /// Appends `bytes` (lossy UTF-8) within the per-string and total limits.
    fn push(&mut self, bytes: &[u8]) -> TextRef {
        let room = self.lim.max_total_text.saturating_sub(self.text.buf.len());
        let max = self.lim.max_text.min(room);
        let lossy = String::from_utf8_lossy(bytes);
        let mut s: &str = &lossy;
        if s.len() > max {
            let mut cut = max;
            while cut > 0 && !s.is_char_boundary(cut) {
                cut -= 1;
            }
            s = &s[..cut];
            self.truncated = true;
        }
        let start = self.text.buf.len() as u32;
        self.text.buf.push_str(s);
        TextRef {
            start,
            len: s.len() as u32,
        }
    }

    /// A binary or atom as text.
    fn string(&mut self, n: NodeId) -> TextRef {
        let t = self.t;
        match t.get(n) {
            Term::Binary { bytes, total } => {
                if (bytes.len() as u64) < total {
                    self.truncated = true;
                }
                self.push(bytes)
            }
            Term::Atom(a) => self.push(t.atom(a).as_bytes()),
            _ => TextRef::default(),
        }
    }

    /// A short rendering of any term (exit reasons): atoms, integers and binaries as they
    /// are, collections as their first atom and `…`.
    fn short(&mut self, n: NodeId) -> TextRef {
        let t = self.t;
        match t.get(n) {
            Term::Atom(_) | Term::Binary { .. } => self.string(n),
            Term::Int(i) => {
                let mut b = [0u8; 24];
                let len = itoa(i, &mut b);
                self.push(&b[..len])
            }
            Term::Tuple { elems, .. } => match elems.first().and_then(|e| t.as_atom(*e)) {
                Some(a) if elems.len() > 1 => {
                    let start = self.text.buf.len() as u32;
                    let mut len = self.push(b"{").len;
                    len += self.push(a.as_bytes()).len;
                    len += self.push(", \u{2026}}".as_bytes()).len;
                    TextRef { start, len }
                }
                Some(a) => self.push(a.as_bytes()),
                None => self.push("{\u{2026}}".as_bytes()),
            },
            Term::List { .. } => self.push("[\u{2026}]".as_bytes()),
            Term::Map { .. } => self.push("%{\u{2026}}".as_bytes()),
            _ => self.push("\u{2026}".as_bytes()),
        }
    }

    fn pid(&mut self, n: NodeId) -> Option<WirePid> {
        let p = self.t.as_pid(n)?;
        let node = self.push(self.t.atom(p.node).as_bytes());
        Some(WirePid {
            node,
            id: p.id,
            serial: p.serial,
            creation: p.creation,
        })
    }

    fn u64_or(&self, m: NodeId, k: &str, d: u64) -> u64 {
        self.t
            .map_get(m, k)
            .and_then(|n| self.t.as_int(n))
            .map_or(d, |i| i.max(0) as u64)
    }

    fn i64_opt(&self, m: NodeId, k: &str) -> Option<i64> {
        self.t.map_get(m, k).and_then(|n| self.t.as_int(n))
    }

    fn bool_or(&self, m: NodeId, k: &str, d: bool) -> bool {
        match self.t.map_get(m, k).and_then(|n| self.t.as_atom(n)) {
            Some("true") => true,
            Some("false") => false,
            _ => d,
        }
    }

    /// A line: a positive integer below 2^24, or `undefined`.
    fn line(&self, m: NodeId, k: &str) -> Option<u32> {
        let i = self.t.map_get(m, k).and_then(|n| self.t.as_int(n))?;
        (1..16_777_216).contains(&i).then_some(i as u32)
    }

    fn mfa(&mut self, n: NodeId) -> Option<Mfa> {
        let t = self.t;
        let e = t.tuple(n);
        if e.len() != 3 {
            return None;
        }
        let (m, f) = (t.as_atom(e[0])?, t.as_atom(e[1])?);
        let a = t.as_int(e[2]).filter(|a| (0..=255).contains(a))?;
        Some(Mfa {
            module: self.push(m.as_bytes()),
            function: self.push(f.as_bytes()),
            arity: a as u8,
        })
    }

    /// The elements of the list at `l`, at most `max_list`, each decoded by `f`.
    fn list<T>(
        &mut self,
        l: NodeId,
        mut f: impl FnMut(&mut Self, NodeId) -> Result<T, DecodeError>,
    ) -> Result<Vec<T>, DecodeError> {
        let t = self.t;
        let Term::List { omitted, .. } = t.get(l) else {
            return Err(DecodeError::Shape("expected a list"));
        };
        let elems = t.list(l);
        let keep = elems.len().min(self.lim.max_list);
        if keep < elems.len() || omitted > 0 {
            self.truncated = true;
        }
        let mut out = Vec::with_capacity(keep);
        for &e in &elems[..keep] {
            out.push(f(self, e)?);
        }
        Ok(out)
    }

    fn paused(&mut self, m: NodeId) -> Result<PausedWire, DecodeError> {
        let t = self.t;
        if !matches!(t.get(m), Term::Map { .. }) {
            return Err(DecodeError::Shape("paused entry is not a map"));
        }
        let pid = t
            .map_get(m, "pid")
            .and_then(|n| self.pid(n))
            .ok_or(DecodeError::Shape("pid"))?;
        let mfa = t
            .map_get(m, "mfa")
            .and_then(|n| self.mfa(n))
            .ok_or(DecodeError::Shape("mfa"))?;
        let reason = match t.map_get(m, "reason").and_then(|n| t.as_atom(n)) {
            Some("breakpoint") | None => StopReason::Breakpoint,
            Some("step") => StopReason::Step,
            Some("raise") => StopReason::Raise,
            Some(other) => StopReason::Other(self.push(other.as_bytes())),
        };
        let raise = match t.map_get(m, "raise") {
            Some(r) if matches!(t.get(r), Term::Map { .. }) => Some(self.raise_info(r)),
            _ => None,
        };
        let step = match t.map_get(m, "step") {
            Some(s) if matches!(t.get(s), Term::Map { .. }) => t
                .map_get(s, "kind")
                .and_then(|n| t.as_atom(n))
                .and_then(StepKind::from_name)
                .map(|kind| StepInfo {
                    kind,
                    from: t.map_get(s, "from").and_then(|n| self.pid(n)),
                    t_step_ns: self.i64_opt(s, "t_step"),
                }),
            _ => None,
        };
        let breakpoint = match t.map_get(m, "breakpoint") {
            Some(b) => match (
                t.map_get(b, "module").and_then(|n| t.as_atom(n)),
                self.line(b, "line"),
            ) {
                (Some(module), Some(line)) => Some((self.push(module.as_bytes()), line)),
                _ => None,
            },
            None => None,
        };
        let registered_name = t
            .map_get(m, "registered_name")
            .and_then(|n| t.as_atom(n))
            .filter(|a| *a != "undefined")
            .map(|a| self.push(a.as_bytes()));
        Ok(PausedWire {
            pid,
            mfa,
            line: self.line(m, "line"),
            reason,
            t_hit_ns: self.i64_opt(m, "t_hit"),
            breakpoint,
            registered_name,
            initial_call: t.map_get(m, "initial_call").and_then(|n| self.mfa(n)),
            message_queue_len: self.u64_or(m, "message_queue_len", 0),
            step,
            raise,
            condition_error: match t.map_get(m, "condition_error") {
                Some(n) if matches!(t.get(n), Term::Binary { .. }) => Some(self.string(n)),
                _ => None,
            },
        })
    }

    /// `module`, `line`, `pid` of a LOG or BREAKPOINT_ERROR event.
    fn bp_event(&mut self, r: NodeId) -> Result<(TextRef, u32, WirePid), DecodeError> {
        let t = self.t;
        let module = t
            .map_get(r, "module")
            .and_then(|n| t.as_atom(n))
            .ok_or(DecodeError::Shape("module"))?;
        let module = self.push(module.as_bytes());
        let line = self.line(r, "line").ok_or(DecodeError::Shape("line"))?;
        let pid = t
            .map_get(r, "pid")
            .and_then(|n| self.pid(n))
            .ok_or(DecodeError::Shape("pid"))?;
        Ok((module, line, pid))
    }

    fn stepping(&mut self, m: NodeId) -> Result<SteppingWire, DecodeError> {
        let t = self.t;
        let pid = t
            .map_get(m, "pid")
            .and_then(|n| self.pid(n))
            .ok_or(DecodeError::Shape("stepping pid"))?;
        let kind = t
            .map_get(m, "kind")
            .and_then(|n| t.as_atom(n))
            .and_then(StepKind::from_name)
            .ok_or(DecodeError::Shape("stepping kind"))?;
        Ok(SteppingWire { pid, kind })
    }

    fn frames(&mut self, l: NodeId, out: &mut FrameSet) -> Result<(), DecodeError> {
        let t = self.t;
        let Term::List { omitted, .. } = t.get(l) else {
            return Err(DecodeError::Shape("frames is not a list"));
        };
        let elems = t.list(l);
        let keep = elems.len().min(self.lim.max_frames);
        if keep < elems.len() {
            self.truncated = true;
        }
        out.omitted += (elems.len() - keep) as u64 + omitted;
        out.frames.reserve(keep);
        for &f in &elems[..keep] {
            if !matches!(t.get(f), Term::Map { .. }) {
                return Err(DecodeError::Shape("frame is not a map"));
            }
            let no = t
                .map_get(f, "frame")
                .and_then(|n| t.as_int(n))
                .filter(|n| (0..=i64::from(u32::MAX)).contains(n))
                .ok_or(DecodeError::Shape("frame number"))? as u32;
            let mfa = t
                .map_get(f, "mfa")
                .and_then(|n| self.mfa(n))
                .ok_or(DecodeError::Shape("frame mfa"))?;
            let file = match t.map_get(f, "file") {
                Some(n) if matches!(t.get(n), Term::Binary { .. }) => Some(self.string(n)),
                _ => None,
            };
            let vars = match t.map_get(f, "vars") {
                Some(vl) => Some(self.vars(vl, &mut out.vars, &mut out.history)?),
                None => None,
            };
            let generated = match t.map_get(f, "generated") {
                Some(g) if matches!(t.get(g), Term::Map { .. }) => {
                    match t.map_get(g, "macro").and_then(|n| t.as_atom(n)) {
                        Some(m) => {
                            let macro_module = self.push(m.as_bytes());
                            let file = match t.map_get(g, "file") {
                                Some(n) if matches!(t.get(n), Term::Binary { .. }) => {
                                    Some(self.string(n))
                                }
                                _ => None,
                            };
                            Some(Generated {
                                macro_module,
                                line: self.line(g, "line"),
                                file,
                                file_line: self.line(g, "file_line"),
                            })
                        }
                        None => None,
                    }
                }
                _ => None,
            };
            out.frames.push(Frame {
                no,
                mfa,
                line: self.line(f, "line"),
                file,
                vars,
                generated,
            });
        }
        Ok(())
    }

    fn vars(
        &mut self,
        l: NodeId,
        out: &mut Vec<Var>,
        hist: &mut Vec<TextRef>,
    ) -> Result<(u32, u32), DecodeError> {
        let t = self.t;
        if !matches!(t.get(l), Term::List { .. }) {
            return Err(DecodeError::Shape("vars is not a list"));
        }
        let elems = t.list(l);
        let keep = elems.len().min(self.lim.max_vars);
        if keep < elems.len() {
            self.truncated = true;
        }
        let start = out.len() as u32;
        for &v in &elems[..keep] {
            let name = t
                .map_get(v, "name")
                .ok_or(DecodeError::Shape("variable name"))?;
            let name = self.string(name);
            let value = match t.map_get(v, "value") {
                Some(n) => self.string(n),
                None => TextRef::default(),
            };
            let slot = match t.map_get(v, "slot") {
                Some(s) => match t.get(s) {
                    Term::Tuple { elems, .. } if elems.len() == 2 => {
                        let n = t
                            .as_int(elems[1])
                            .filter(|n| (0..=i64::from(u32::MAX)).contains(n));
                        match (t.as_atom(elems[0]), n) {
                            (Some("x"), Some(n)) => Slot::X(n as u32),
                            (Some("y"), Some(n)) => Slot::Y(n as u32),
                            _ => Slot::Unknown,
                        }
                    }
                    Term::Atom(_) if t.as_atom(s) == Some("literal") => Slot::Literal,
                    _ => Slot::Unknown,
                },
                None => Slot::Unknown,
            };
            let rebound = self.u64_or(v, "rebound", 0).min(u64::from(u32::MAX)) as u32;
            let macro_module = t
                .map_get(v, "macro")
                .and_then(|n| t.as_atom(n))
                .filter(|a| *a != "none" && *a != "nil")
                .map(|a| self.push(a.as_bytes()));
            let h0 = hist.len() as u32;
            if let Some(hl) = t.map_get(v, "history")
                && matches!(t.get(hl), Term::List { .. })
            {
                let hs = t.list(hl);
                let keep = hs.len().min(MAX_HISTORY);
                if keep < hs.len() {
                    self.truncated = true;
                }
                for &h in &hs[..keep] {
                    let r = self.string(h);
                    hist.push(r);
                }
            }
            let stage = match t.map_get(v, "pipe") {
                Some(p) if matches!(t.get(p), Term::Map { .. }) => {
                    let small = |k: &str| {
                        t.map_get(p, k)
                            .and_then(|n| t.as_int(n))
                            .filter(|n| (0..=i64::from(u16::MAX)).contains(n))
                            .map(|n| n as u16)
                            .ok_or(DecodeError::Shape("pipeline stage"))
                    };
                    let index = small("stage")?;
                    let count = small("stages")?;
                    let label = match t.map_get(p, "label") {
                        Some(n) if matches!(t.get(n), Term::Binary { .. }) => self.string(n),
                        _ => TextRef::default(),
                    };
                    Some(Stage {
                        index,
                        count,
                        line: self.line(p, "line"),
                        head: self.line(p, "head"),
                        label,
                    })
                }
                _ => None,
            };
            out.push(Var {
                name,
                value,
                slot,
                rebound,
                macro_module,
                history: (h0, hist.len() as u32),
                stage,
            });
        }
        Ok((start, out.len() as u32))
    }

    fn breakpoint(&mut self, m: NodeId) -> Result<BreakpointWire, DecodeError> {
        let t = self.t;
        if !matches!(t.get(m), Term::Map { .. }) {
            return Err(DecodeError::Shape("breakpoint is not a map"));
        }
        // An atom; a binary for a breakpoint waiting for its module (BREAKPOINT_SET_PENDING:
        // the helper makes no atom of a name it has not loaded).
        let module = t
            .map_get(m, "module")
            .and_then(|n| match t.get(n) {
                Term::Binary { bytes, total } if (bytes.len() as u64) == total => Some(bytes),
                _ => t.as_atom(n).map(str::as_bytes),
            })
            .ok_or(DecodeError::Shape("breakpoint module"))?;
        let module = self.push(module);
        let requested_line = self
            .line(m, "requested_line")
            .ok_or(DecodeError::Shape("requested_line"))?;
        let status = t
            .map_get(m, "status")
            .and_then(|n| t.as_atom(n))
            .map_or(Status::Unknown, Status::from_atom);
        let reason = t
            .map_get(m, "reason")
            .and_then(|n| t.as_atom(n))
            .filter(|a| *a != "undefined")
            .map(|a| self.push(a.as_bytes()));
        let functions = match t.map_get(m, "functions") {
            Some(l) if matches!(t.get(l), Term::List { .. }) => {
                let elems = t.list(l);
                let keep = elems.len().min(self.lim.max_list);
                let mut fs = Vec::with_capacity(keep.min(16));
                for &f in &elems[..keep] {
                    let e = t.tuple(f);
                    if let [name, arity] = e
                        && let (Some(name), Some(arity)) = (t.as_atom(*name), t.as_int(*arity))
                        && (0..=255).contains(&arity)
                    {
                        let r = self.push(name.as_bytes());
                        fs.push((r, arity as u8));
                    }
                }
                fs
            }
            _ => Vec::new(),
        };
        let scope = match t.map_get(m, "scope") {
            None => WireScope::Any,
            Some(s) => match t.get(s) {
                Term::Pid(_) => self.pid(s).map_or(WireScope::Any, WireScope::Pid),
                Term::Tuple { elems, .. }
                    if elems.len() == 2 && t.as_atom(elems[0]) == Some("name") =>
                {
                    WireScope::Name(self.string(elems[1]))
                }
                Term::Tuple { elems, .. }
                    if elems.len() == 4 && t.as_atom(elems[0]) == Some("message") =>
                {
                    let target = match t.get(elems[1]) {
                        Term::Pid(_) => self.pid(elems[1]).map(WireTarget::Pid),
                        Term::Tuple { elems: n, .. }
                            if n.len() == 2 && t.as_atom(n[0]) == Some("name") =>
                        {
                            Some(WireTarget::Name(self.string(n[1])))
                        }
                        _ => None,
                    };
                    match target {
                        Some(target) => WireScope::Message {
                            target,
                            pattern: self.string(elems[3]),
                        },
                        None => WireScope::Any,
                    }
                }
                _ => WireScope::Any,
            },
        };
        Ok(BreakpointWire {
            module,
            requested_line,
            line: self.line(m, "line"),
            status,
            reason,
            functions,
            scope,
            hits: self.u64_or(m, "hits", 0),
            set_us: t
                .map_get(m, "set_us")
                .and_then(|n| t.as_int(n))
                .map(|i| i.max(0) as u64),
            options: self.options(m),
            generated: self.macro_call(m),
        })
    }

    fn macro_call(&mut self, m: NodeId) -> Option<MacroCall> {
        let t = self.t;
        let g = t.map_get(m, "generated")?;
        if !matches!(t.get(g), Term::Map { .. }) {
            return None;
        }
        let name = t.map_get(g, "macro").and_then(|n| t.as_atom(n))?;
        let macro_module = self.push(name.as_bytes());
        Some(MacroCall {
            macro_module,
            line: self.line(g, "line"),
        })
    }

    fn options(&mut self, m: NodeId) -> OptionsWire {
        let t = self.t;
        let src = |d: &mut Self, k: &str| match t.map_get(m, k) {
            Some(n) if matches!(t.get(n), Term::Binary { .. }) => Some(d.string(n)),
            _ => None,
        };
        let condition = src(self, "condition");
        let log = src(self, "log");
        let last_error = src(self, "last_error");
        let hit_count = t.map_get(m, "hit_count").and_then(|h| {
            let e = t.tuple(h);
            if e.len() != 2 {
                return None;
            }
            let mode = t.as_atom(e[0]).and_then(HitMode::from_name)?;
            let n = t.as_int(e[1]).filter(|n| *n > 0)? as u64;
            Some(HitCount { mode, n })
        });
        OptionsWire {
            condition,
            log,
            hit_count,
            count: self.u64_or(m, "count", 0),
            errors: self.u64_or(m, "errors", 0),
            last_error,
            logged: self.u64_or(m, "logged", 0),
            log_dropped: self.u64_or(m, "log_dropped", 0),
        }
    }

    fn pending(&mut self, m: NodeId) -> Result<PendingWire, DecodeError> {
        let t = self.t;
        let module = t
            .map_get(m, "module")
            .and_then(|n| t.as_atom(n))
            .ok_or(DecodeError::Shape("pending module"))?;
        let module = self.push(module.as_bytes());
        let instrument = t.map_get(m, "op").and_then(|n| t.as_atom(n)) != Some("restore");
        let pids = match t.map_get(m, "pids") {
            Some(l) if matches!(t.get(l), Term::List { .. }) => {
                let elems = t.list(l);
                let keep = elems.len().min(self.lim.max_list);
                if keep < elems.len() {
                    self.truncated = true;
                }
                let mut ps = Vec::with_capacity(keep);
                for &p in &elems[..keep] {
                    if let Some(p) = self.pid(p) {
                        ps.push(p);
                    }
                }
                ps
            }
            _ => Vec::new(),
        };
        Ok(PendingWire {
            module,
            instrument,
            pids,
        })
    }
}

/// Earlier versions kept per variable (the engine sends ≤ 8).
const MAX_HISTORY: usize = 8;

/// Decimal digits of `i` into `b`; returns the length.
fn itoa(i: i64, b: &mut [u8; 24]) -> usize {
    let mut n = i.unsigned_abs();
    let mut tmp = [0u8; 24];
    let mut len = 0;
    loop {
        tmp[len] = b'0' + (n % 10) as u8;
        len += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let mut o = 0;
    if i < 0 {
        b[0] = b'-';
        o = 1;
    }
    for k in 0..len {
        b[o + k] = tmp[len - 1 - k];
    }
    o + len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn itoa_writes_decimal() {
        let mut b = [0u8; 24];
        for v in [0i64, 7, -7, 1234567890, i64::MIN, i64::MAX] {
            let n = itoa(v, &mut b);
            assert_eq!(std::str::from_utf8(&b[..n]).unwrap(), v.to_string());
        }
    }
}
