//! Evaluate and trace in the running app (ticket C-20; ADRs 0640–0645).
//!
//! Requests `0x0360..=0x036F` ([`CAP_LIVE`]) to any VM the IDE started with the helper: the
//! running app, an IEx session, the macro viewer's scratch VM. The helper side is
//! `helper/src/iridis_helper_live.erl`, on DBG-05's evaluation engine (`iridis_dbg_eval`) and
//! DBG-07's trace engine (`iridis_dbg_trace`, its `calls` kind).
//!
//! - **Trust (G9, ADR 0641).** Every request takes the folder's [`TrustedProject`] and is
//!   refused with [`RuntimeError::Untrusted`] before anything is sent when the grant is no
//!   longer valid. Untrusted folders have no VM to send to in the first place
//!   ([`RuntimeListener::launch`](super::RuntimeListener::launch) needs the same token).
//! - **Evaluate.** [`RuntimeClient::evaluate`] answers an [`EvalOutcome`]: a bounded, masked
//!   first view of the value ([`TermPart`], so it pages through
//!   [`TermView`](super::inspect::TermView) like a debugger value) and a handle whose parts
//!   [`RuntimeClient::eval_value`] fetches on demand; or the error with its kind and, for a
//!   syntax error, its position in the source.
//! - **Trace.** [`RuntimeClient::trace_start`] starts a bounded call trace that stops by
//!   itself (N calls, T seconds, a call rate, a backlog); [`RuntimeClient::trace_read`]
//!   long-polls its changed entries by revision and [`CallLog`] folds them.
//!
//! Nothing here logs or persists values; `Debug` output of the types carries their previews
//! only as the helper bounded and masked them.

use std::path::Path;
use std::time::Duration;

use ide_mix::TrustedProject;

use super::protocol::{
    CAP_LIVE, OwnedPid, PathStep, RuntimeError, SHAPE, TermPart, boolean, field, method, text, uint,
};
use super::session::{PendingReply, RuntimeClient};
use super::term::{DecodeError, EtfWriter, NodeId, Term, TermTree};
use crate::channel::Message;

/// Extra time the host waits beyond the helper's own deadline.
const MARGIN: Duration = Duration::from_millis(1500);

/// Bounds of the first view of a value (the helper's `iridis_helper_term` limits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValueBounds {
    /// Nesting levels shown before a subterm is cut (fetched by path later).
    pub depth: u32,
    /// Elements per collection before the rest is paged.
    pub elements: u32,
    /// Bytes per binary.
    pub binary_bytes: u32,
    /// Bytes of the whole answer.
    pub budget: u32,
}

impl Default for ValueBounds {
    /// An inline result: three levels, 50 elements, 64 KiB.
    fn default() -> Self {
        ValueBounds {
            depth: 3,
            elements: 50,
            binary_bytes: 1024,
            budget: 64 * 1024,
        }
    }
}

/// One evaluation.
#[derive(Clone, Copy, Debug)]
pub struct EvalRequest<'a> {
    /// Elixir source (at most 64 KiB).
    pub source: &'a str,
    /// The file the expression is in: its `alias`/`import`/`require`/`use` in scope at
    /// `line` apply (ADR 0571).
    pub file: Option<&'a Path>,
    /// The enclosing module (`Elixir.Shop.Catalog`): `__MODULE__`.
    pub module: Option<&'a str>,
    /// 1-based line of the expression's start in `file`.
    pub line: u32,
    /// The file's text when it differs from the disk (an unsaved buffer).
    pub text: Option<&'a str>,
    /// The helper kills the evaluation after this (1 ms to 60 s).
    pub timeout: Duration,
    /// Bounds of the first view.
    pub bounds: ValueBounds,
}

impl<'a> EvalRequest<'a> {
    /// `source` with no position (Kernel only), a 5 s timeout, inline bounds.
    pub fn new(source: &'a str) -> Self {
        EvalRequest {
            source,
            file: None,
            module: None,
            line: 1,
            text: None,
            timeout: Duration::from_secs(5),
            bounds: ValueBounds::default(),
        }
    }
}

/// Why an evaluation produced no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalErrorKind {
    /// The source does not parse.
    Syntax,
    /// It parses but does not compile (an undefined function, a missing variable).
    Compile,
    /// It raised.
    Error,
    /// It threw.
    Throw,
    /// It exited.
    Exit,
    /// It did not finish within the timeout and was killed.
    Timeout,
    /// The evaluating process died.
    Crashed,
    /// The VM does not run Elixir.
    NoElixir,
    /// Anything else the helper reported.
    Other,
}

impl EvalErrorKind {
    fn from_atom(a: &str) -> EvalErrorKind {
        match a {
            "syntax" => EvalErrorKind::Syntax,
            "compile" => EvalErrorKind::Compile,
            "error" => EvalErrorKind::Error,
            "throw" => EvalErrorKind::Throw,
            "exit" => EvalErrorKind::Exit,
            "timeout" => EvalErrorKind::Timeout,
            "crashed" => EvalErrorKind::Crashed,
            "no_elixir" => EvalErrorKind::NoElixir,
            _ => EvalErrorKind::Other,
        }
    }

    /// A short title: "Syntax error", "Raised", ...
    pub fn title(self) -> &'static str {
        match self {
            EvalErrorKind::Syntax => "Syntax error",
            EvalErrorKind::Compile => "Does not compile",
            EvalErrorKind::Error => "Raised",
            EvalErrorKind::Throw => "Threw",
            EvalErrorKind::Exit => "Exited",
            EvalErrorKind::Timeout => "Timed out",
            EvalErrorKind::Crashed => "Crashed",
            EvalErrorKind::NoElixir => "No Elixir",
            EvalErrorKind::Other => "Failed",
        }
    }
}

/// An evaluation's error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvalError {
    /// What went wrong.
    pub kind: EvalErrorKind,
    /// The message (`** (KeyError) key :a not found`), masked by the helper.
    pub message: String,
    /// For a syntax error: where the parser stopped, 1-based, in the source.
    pub line: Option<u32>,
    /// Column of the same.
    pub column: Option<u32>,
}

/// An evaluation's value.
#[derive(Clone, Debug)]
pub struct EvalValue {
    /// The first view, bounded and masked (cut parts are fetched by path).
    pub part: TermPart,
    /// `inspect` of a masked copy, at most 4 KiB.
    pub preview: String,
    /// The helper keeps the value under this handle for [`RuntimeClient::eval_value`] (at
    /// most 32 per connection; the oldest go first).
    pub handle: u64,
    /// The whole expression was masked (it ends in a secret name).
    pub masked: bool,
    /// Time spent running the compiled expression.
    pub run: Duration,
    /// Time in the helper (environment, compile, run, bounding).
    pub helper: Duration,
}

/// What an evaluation produced.
#[derive(Clone, Debug)]
pub enum EvalOutcome {
    /// A value.
    Value(Box<EvalValue>),
    /// An error.
    Error(EvalError),
}

fn trusted(grant: &TrustedProject) -> Result<(), RuntimeError> {
    if grant.is_valid() {
        Ok(())
    } else {
        Err(RuntimeError::Untrusted)
    }
}

fn ms(d: Duration) -> i64 {
    d.as_millis().min(i64::MAX as u128) as i64
}

fn bounds(w: &mut EtfWriter, b: &ValueBounds) {
    w.atom("depth").int(i64::from(b.depth));
    w.atom("elems").int(i64::from(b.elements));
    w.atom("bin").int(i64::from(b.binary_bytes));
    w.atom("budget").int(i64::from(b.budget));
}

/// The EVAL payload.
pub fn encode_eval(r: &EvalRequest<'_>) -> Vec<u8> {
    let mut w = EtfWriter::new();
    let file = r.file.and_then(Path::to_str);
    let n =
        7 + u32::from(file.is_some()) + u32::from(r.module.is_some()) + u32::from(r.text.is_some());
    w.map(n);
    w.atom("source").binary(r.source.as_bytes());
    w.atom("line").int(i64::from(r.line.max(1)));
    w.atom("timeout").int(ms(r.timeout).max(1));
    bounds(&mut w, &r.bounds);
    if let Some(f) = file {
        w.atom("file").binary(f.as_bytes());
    }
    if let Some(m) = r.module {
        w.atom("module").binary(m.as_bytes());
    }
    if let Some(t) = r.text {
        w.atom("text").binary(t.as_bytes());
    }
    w.finish()
}

/// Decodes an EVAL answer.
pub fn decode_eval(payload: &[u8]) -> Result<EvalOutcome, DecodeError> {
    let tree = std::sync::Arc::new(TermTree::decode(payload)?);
    let t = &*tree;
    let r = t.root();
    if boolean(t, field(t, r, "ok")?) {
        let preview = text(t, field(t, r, "preview")?);
        let handle = uint(t, field(t, r, "handle")?, "handle")?;
        let us = |k: &'static str| -> Result<Duration, DecodeError> {
            Ok(match t.map_get(r, k) {
                Some(n) => Duration::from_micros(uint(t, n, k)?),
                None => Duration::ZERO,
            })
        };
        let run = us("us")?;
        let helper = us("total_us")?;
        let part = TermPart::from_map(tree.clone(), r)?;
        // The whole expression ends in a secret name (ADR 0572): masked as one value.
        let masked = preview == "*****" && part.masked > 0;
        Ok(EvalOutcome::Value(Box::new(EvalValue {
            part,
            preview,
            handle,
            masked,
            run,
            helper,
        })))
    } else {
        let kind = EvalErrorKind::from_atom(t.as_atom(field(t, r, "kind")?).unwrap_or(""));
        let message = t
            .map_get(r, "message")
            .map(|n| text(t, n))
            .unwrap_or_default();
        let pos = |k| {
            t.map_get(r, k)
                .and_then(|n| t.as_int(n))
                .and_then(|i| u32::try_from(i).ok())
        };
        Ok(EvalOutcome::Error(EvalError {
            kind,
            message,
            line: pos("line"),
            column: pos("column"),
        }))
    }
}

/// The EVAL_VALUE payload: the part at `path` of the value kept under `handle`, from element
/// `offset` of that collection.
pub fn encode_eval_value(handle: u64, path: &[PathStep], offset: u64, b: &ValueBounds) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(7);
    w.atom("handle").int(handle.min(i64::MAX as u64) as i64);
    w.atom("path").list(path.len() as u32);
    if !path.is_empty() {
        for s in path {
            s.write(&mut w);
        }
        w.nil();
    }
    w.atom("offset").int(offset.min(i64::MAX as u64) as i64);
    bounds(&mut w, b);
    w.finish()
}

// ---------------------------------------------------------------------------------------
// Call traces

/// What to trace and when to stop.
#[derive(Clone, Copy, Debug)]
pub struct TraceSpec<'a> {
    /// The module as the VM names it (`Elixir.ShopWeb.ProductController`).
    pub module: &'a str,
    /// One function, or `None` for the whole module.
    pub function: Option<&'a str>,
    /// One arity, or `None` for all of `function`'s.
    pub arity: Option<u8>,
    /// Stops after this many calls (1–1,000).
    pub max_calls: u32,
    /// Stops after this long (0.1–300 s).
    pub max_time: Duration,
    /// Stops when more calls than this arrive in one second (1–5,000).
    pub max_rate: u32,
    /// Bytes of each args and return preview (64–4,096).
    pub preview: u32,
}

impl<'a> TraceSpec<'a> {
    /// `function` of `module`, all arities: 100 calls, 30 s, 1,000 calls a second, 480-byte
    /// previews (ADR 0642).
    pub fn new(module: &'a str, function: Option<&'a str>) -> Self {
        TraceSpec {
            module,
            function,
            arity: None,
            max_calls: 100,
            max_time: Duration::from_secs(30),
            max_rate: 1000,
            preview: 480,
        }
    }
}

/// The TRACE_START payload.
pub fn encode_trace_start(s: &TraceSpec<'_>) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(5 + u32::from(s.function.is_some()) + u32::from(s.arity.is_some()));
    w.atom("module").binary(s.module.as_bytes());
    w.atom("max_calls").int(i64::from(s.max_calls));
    w.atom("max_ms").int(ms(s.max_time));
    w.atom("max_rate").int(i64::from(s.max_rate));
    w.atom("preview").int(i64::from(s.preview));
    if let Some(f) = s.function {
        w.atom("function").binary(f.as_bytes());
    }
    if let Some(a) = s.arity {
        w.atom("arity").int(i64::from(a));
    }
    w.finish()
}

/// A started trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceStarted {
    /// The trace's ID in this VM.
    pub id: u64,
    /// The functions traced (name, arity).
    pub functions: Vec<(String, u8)>,
    /// Of those, tail loops traced for calls only (no return or timing).
    pub loops: usize,
    /// The bounds the helper applied.
    pub max_calls: u32,
    /// Same.
    pub max_time: Duration,
    /// Time to set the trace up in the VM.
    pub setup: Duration,
}

fn fun_arity(t: &TermTree, n: NodeId) -> Option<(String, u8)> {
    match t.tuple(n) {
        [f, a] => Some((
            text(t, *f),
            t.as_int(*a).and_then(|x| u8::try_from(x).ok())?,
        )),
        _ => None,
    }
}

/// Decodes a TRACE_START answer.
pub fn decode_trace_started(payload: &[u8]) -> Result<TraceStarted, DecodeError> {
    let t = TermTree::decode(payload)?;
    let r = t.root();
    let functions: Vec<(String, u8)> = t
        .list(field(&t, r, "functions")?)
        .iter()
        .filter_map(|n| fun_arity(&t, *n))
        .collect();
    let loops = t.map_get(r, "loops").map_or(0, |n| t.list(n).len());
    Ok(TraceStarted {
        id: uint(&t, field(&t, r, "id")?, "id")?,
        functions,
        loops,
        max_calls: uint(&t, field(&t, r, "max_calls")?, "max_calls")?.min(u64::from(u32::MAX))
            as u32,
        max_time: Duration::from_millis(uint(&t, field(&t, r, "max_ms")?, "max_ms")?),
        setup: Duration::from_micros(
            t.map_get(r, "setup_us")
                .map_or(Ok(0), |n| uint(&t, n, "setup_us"))?,
        ),
    })
}

/// A trace's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceState {
    /// Recording calls.
    Running,
    /// The N-th call was recorded; the last calls' returns are awaited (at most 1 s).
    Draining,
    /// Stopped (see [`StopReason`]); its entries stay readable.
    Stopped,
}

/// Why a trace stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// It recorded its N calls.
    Calls,
    /// Its time ran out.
    Time,
    /// More calls a second than its rate allowed.
    Rate,
    /// The helper's backlog of trace messages grew too long.
    Overload,
    /// Stopped by request.
    Stopped,
    /// Anything else.
    Other,
}

impl StopReason {
    fn from_atom(a: &str) -> StopReason {
        match a {
            "calls" => StopReason::Calls,
            "time" => StopReason::Time,
            "rate" => StopReason::Rate,
            "overload" => StopReason::Overload,
            "stopped" => StopReason::Stopped,
            _ => StopReason::Other,
        }
    }

    /// "after 50 calls"-style text needs the counts; this is the reason alone.
    pub fn text(self) -> &'static str {
        match self {
            StopReason::Calls => "reached its call limit",
            StopReason::Time => "reached its time limit",
            StopReason::Rate => "stopped: too many calls a second",
            StopReason::Overload => "stopped: the VM could not keep up",
            StopReason::Stopped => "stopped",
            StopReason::Other => "ended",
        }
    }
}

/// Where a call came from (`caller_line`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// Calling module.
    pub module: String,
    /// Calling function (`-index/2-fun-0-` for a fun's).
    pub function: String,
    /// Its arity.
    pub arity: u8,
    /// Its source file, as compiled.
    pub file: Option<String>,
    /// The line of the call.
    pub line: Option<u32>,
}

/// How a call ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallResult {
    /// Not yet (or the trace stopped first).
    Pending,
    /// A tail loop: traced for calls only.
    Untraced,
    /// Returned this (preview).
    Returned(String),
    /// Raised, threw or exited.
    Raised {
        /// `error`, `throw`, `exit`.
        class: String,
        /// `Elixir.KeyError`, when known.
        kind: Option<String>,
        /// The exception's message, when known without user code.
        message: Option<String>,
        /// Preview of the reason.
        preview: String,
    },
}

/// One traced call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallEntry {
    /// 1-based call number in its trace.
    pub seq: u64,
    /// The process that called.
    pub pid: OwnedPid,
    /// The traced function (name, arity).
    pub function: String,
    /// Its arity.
    pub arity: u8,
    /// Arguments preview: `(%Plug.Conn{…}, %{})`.
    pub args: String,
    /// Where it was called from.
    pub caller: Option<Caller>,
    /// How it ended.
    pub result: CallResult,
    /// Call to return or exception.
    pub duration: Option<Duration>,
    /// When it was called, Erlang monotonic ns (see [`TracePage::system_ns`]).
    pub at_ns: i64,
}

/// A TRACE_READ answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TracePage {
    /// The trace.
    pub id: u64,
    /// Read the next page after this revision.
    pub rev: u64,
    /// More changed entries wait (read again at once).
    pub more: bool,
    /// The trace's state.
    pub state: TraceState,
    /// Why it stopped.
    pub reason: Option<StopReason>,
    /// Calls recorded.
    pub calls: u64,
    /// Calls seen (also after the N-th).
    pub seen: u64,
    /// The call limit.
    pub max_calls: u64,
    /// The time limit.
    pub max_time: Duration,
    /// Recorded calls still awaiting their return.
    pub pending: u64,
    /// Since the trace started (to its stop).
    pub elapsed: Duration,
    /// Entries that changed, oldest change first.
    pub entries: Vec<CallEntry>,
    /// `erlang:time_offset(nanosecond)` in the VM: system time = monotonic + offset.
    pub offset_ns: i64,
}

impl TracePage {
    /// An entry's call time as Unix ns.
    pub fn system_ns(&self, e: &CallEntry) -> i64 {
        e.at_ns.saturating_add(self.offset_ns)
    }
}

/// The TRACE_READ payload: entries changed after revision `after`, at most `limit`; with
/// none yet, the helper waits up to `wait`.
pub fn encode_trace_read(id: u64, after: u64, limit: u32, wait: Duration) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(4);
    w.atom("id").int(id.min(i64::MAX as u64) as i64);
    w.atom("after").int(after.min(i64::MAX as u64) as i64);
    w.atom("limit").int(i64::from(limit));
    w.atom("wait").int(ms(wait));
    w.finish()
}

/// The TRACE_STOP payload.
pub fn encode_trace_stop(id: u64) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(1);
    w.atom("id").int(id.min(i64::MAX as u64) as i64);
    w.finish()
}

fn opt_text(t: &TermTree, n: Option<NodeId>) -> Option<String> {
    let n = n?;
    match t.get(n) {
        Term::Binary { .. } => Some(text(t, n)),
        _ => None,
    }
}

fn caller(t: &TermTree, n: NodeId) -> Option<Caller> {
    let mfa = t.map_get(n, "mfa")?;
    let [m, f, a] = t.tuple(mfa) else {
        return None;
    };
    Some(Caller {
        module: text(t, *m),
        function: text(t, *f),
        arity: t.as_int(*a).and_then(|x| u8::try_from(x).ok())?,
        file: opt_text(t, t.map_get(n, "file")),
        line: t
            .map_get(n, "line")
            .and_then(|l| t.as_int(l))
            .and_then(|l| u32::try_from(l).ok()),
    })
}

fn result(t: &TermTree, n: NodeId) -> CallResult {
    if let Some(a) = t.as_atom(n) {
        return if a == "untraced" {
            CallResult::Untraced
        } else {
            CallResult::Pending
        };
    }
    match t.tuple(n) {
        [tag, v] if t.as_atom(*tag) == Some("return") => CallResult::Returned(text(t, *v)),
        [tag, class, kind, msg, preview] if t.as_atom(*tag) == Some("exception") => {
            CallResult::Raised {
                class: text(t, *class),
                kind: opt_text(t, Some(*kind)),
                message: opt_text(t, Some(*msg)),
                preview: text(t, *preview),
            }
        }
        _ => CallResult::Pending,
    }
}

fn entry(t: &TermTree, n: NodeId) -> Result<CallEntry, DecodeError> {
    let pid = t.as_pid(field(t, n, "pid")?).ok_or(SHAPE("pid"))?;
    let mfa = field(t, n, "mfa")?;
    let (function, arity) = match t.tuple(mfa) {
        [_, f, a] => (
            text(t, *f),
            t.as_int(*a)
                .and_then(|x| u8::try_from(x).ok())
                .ok_or(SHAPE("arity"))?,
        ),
        _ => return Err(SHAPE("mfa")),
    };
    let duration = t
        .map_get(n, "us")
        .and_then(|u| t.as_int(u))
        .and_then(|u| u64::try_from(u).ok())
        .map(Duration::from_micros);
    Ok(CallEntry {
        seq: uint(t, field(t, n, "seq")?, "seq")?,
        pid: OwnedPid::from_tree(t, pid),
        function,
        arity,
        args: text(t, field(t, n, "args")?),
        caller: t.map_get(n, "caller").and_then(|c| caller(t, c)),
        result: result(t, field(t, n, "result")?),
        duration,
        at_ns: t.map_get(n, "t").and_then(|x| t.as_int(x)).unwrap_or(0),
    })
}

/// Decodes a TRACE_READ (or TRACE_STOP: no entries) answer.
pub fn decode_trace_page(payload: &[u8]) -> Result<TracePage, DecodeError> {
    let t = TermTree::decode(payload)?;
    let r = t.root();
    let state = match t.as_atom(field(&t, r, "state")?) {
        Some("running") => TraceState::Running,
        Some("draining") => TraceState::Draining,
        _ => TraceState::Stopped,
    };
    let reason = t
        .map_get(r, "reason")
        .and_then(|n| t.as_atom(n))
        .filter(|a| *a != "undefined")
        .map(StopReason::from_atom);
    let u = |k: &'static str| -> Result<u64, DecodeError> {
        match t.map_get(r, k) {
            Some(n) => uint(&t, n, k),
            None => Ok(0),
        }
    };
    let entries = match t.map_get(r, "entries") {
        Some(l) => t
            .list(l)
            .iter()
            .map(|n| entry(&t, *n))
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    Ok(TracePage {
        id: u("id")?,
        rev: u("rev")?,
        more: t.map_get(r, "more").is_some_and(|n| boolean(&t, n)),
        state,
        reason,
        calls: u("calls")?,
        seen: u("seen")?,
        max_calls: u("max_calls")?,
        max_time: Duration::from_millis(u("max_ms")?),
        pending: u("pending")?,
        elapsed: Duration::from_millis(u("elapsed_ms")?),
        entries,
        offset_ns: t
            .map_get(r, "offset_ns")
            .and_then(|n| t.as_int(n))
            .unwrap_or(0),
    })
}

/// A trace's entries as the host keeps them: sorted by call number, each replaced when its
/// return arrives. Bounded by the trace's call limit (≤ 1,000).
#[derive(Clone, Debug, Default)]
pub struct CallLog {
    /// The trace's ID.
    pub id: u64,
    /// Entries by call number.
    pub entries: Vec<CallEntry>,
    /// Revision to read after.
    pub rev: u64,
    /// The last page's summary fields (state, counts); `None` before the first page.
    pub last: Option<TracePage>,
}

impl CallLog {
    /// An empty log of trace `id`.
    pub fn new(id: u64) -> CallLog {
        CallLog {
            id,
            ..CallLog::default()
        }
    }

    /// Folds a page in. Returns how many entries were new.
    pub fn apply(&mut self, mut page: TracePage) -> usize {
        let mut new = 0;
        for e in page.entries.drain(..) {
            match self.entries.binary_search_by_key(&e.seq, |x| x.seq) {
                Ok(i) => self.entries[i] = e,
                Err(i) => {
                    self.entries.insert(i, e);
                    new += 1;
                }
            }
        }
        self.rev = self.rev.max(page.rev);
        self.last = Some(page);
        new
    }

    /// The trace stopped and every change was read.
    pub fn finished(&self) -> bool {
        self.last
            .as_ref()
            .is_some_and(|p| p.state == TraceState::Stopped && !p.more)
    }

    /// Durations of returned calls, sorted (for percentiles).
    pub fn durations(&self) -> Vec<Duration> {
        let mut d: Vec<Duration> = self
            .entries
            .iter()
            .filter(|e| matches!(e.result, CallResult::Returned(_)))
            .filter_map(|e| e.duration)
            .collect();
        d.sort_unstable();
        d
    }
}

impl RuntimeClient {
    fn live(&self, grant: &TrustedProject) -> Result<(), RuntimeError> {
        trusted(grant)?;
        self.require(CAP_LIVE, "evaluate and trace")
    }

    /// Evaluates `req` in the VM (ADR 0640). Trusted folders only.
    pub fn evaluate(
        &self,
        grant: &TrustedProject,
        req: &EvalRequest<'_>,
    ) -> Result<PendingReply<EvalOutcome>, RuntimeError> {
        self.live(grant)?;
        let p = encode_eval(req);
        self.send(
            method::EVAL,
            &p,
            req.timeout + Duration::from_secs(2) + MARGIN,
            |m: &Message| Ok(decode_eval(&m.payload)?),
        )
    }

    /// A part of a kept evaluation result: the subterm at `path`, from element `offset` of
    /// that collection. A value no longer kept answers [`RuntimeError::NotFound`].
    pub fn eval_value(
        &self,
        grant: &TrustedProject,
        handle: u64,
        path: &[PathStep],
        offset: u64,
        b: &ValueBounds,
    ) -> Result<PendingReply<TermPart>, RuntimeError> {
        self.live(grant)?;
        let p = encode_eval_value(handle, path, offset, b);
        self.send(
            method::EVAL_VALUE,
            &p,
            Duration::from_secs(5) + MARGIN,
            |m: &Message| Ok(TermPart::decode(&m.payload)?),
        )
    }

    /// Drops kept results (`None`: all of this connection's).
    pub fn eval_release(&self, handles: Option<&[u64]>) -> Result<PendingReply<u64>, RuntimeError> {
        self.require(CAP_LIVE, "evaluate and trace")?;
        let mut w = EtfWriter::new();
        w.map(1).atom("handles");
        match handles {
            None => {
                w.atom("all");
            }
            Some(hs) => {
                w.list(hs.len() as u32);
                if !hs.is_empty() {
                    for h in hs {
                        w.int((*h).min(i64::MAX as u64) as i64);
                    }
                    w.nil();
                }
            }
        }
        let p = w.finish();
        self.send(
            method::EVAL_RELEASE,
            &p,
            Duration::from_secs(5) + MARGIN,
            |m: &Message| {
                let t = TermTree::decode(&m.payload)?;
                Ok(t.map_get(t.root(), "released")
                    .and_then(|n| t.as_int(n))
                    .unwrap_or(0)
                    .max(0) as u64)
            },
        )
    }

    /// Starts a bounded call trace (ADR 0642). Trusted folders only.
    pub fn trace_start(
        &self,
        grant: &TrustedProject,
        spec: &TraceSpec<'_>,
    ) -> Result<PendingReply<TraceStarted>, RuntimeError> {
        self.live(grant)?;
        let p = encode_trace_start(spec);
        self.send(
            method::TRACE_START,
            &p,
            Duration::from_secs(5) + MARGIN,
            |m: &Message| Ok(decode_trace_started(&m.payload)?),
        )
    }

    /// Stops trace `id`; the answer is its summary (no entries). Needs no grant: stopping
    /// is always allowed (revoking trust stops traces too).
    pub fn trace_stop(&self, id: u64) -> Result<PendingReply<TracePage>, RuntimeError> {
        self.require(CAP_LIVE, "evaluate and trace")?;
        let p = encode_trace_stop(id);
        self.send(
            method::TRACE_STOP,
            &p,
            Duration::from_secs(5) + MARGIN,
            |m: &Message| Ok(decode_trace_page(&m.payload)?),
        )
    }

    /// Trace `id`'s entries changed after revision `after` (at most `limit`); with none
    /// yet and the trace running, the helper answers within `wait` (≤ 10 s), as soon as
    /// there are some (one answer per 20 ms burst).
    pub fn trace_read(
        &self,
        id: u64,
        after: u64,
        limit: u32,
        wait: Duration,
    ) -> Result<PendingReply<TracePage>, RuntimeError> {
        self.require(CAP_LIVE, "evaluate and trace")?;
        let wait = wait.min(Duration::from_secs(10));
        let p = encode_trace_read(id, after, limit, wait);
        self.send(
            method::TRACE_READ,
            &p,
            wait + Duration::from_secs(3) + MARGIN,
            |m: &Message| Ok(decode_trace_page(&m.payload)?),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_count(payload: &[u8]) -> usize {
        let t = TermTree::decode(payload).unwrap();
        match t.get(t.root()) {
            Term::Map { .. } => [
                "source", "line", "timeout", "depth", "elems", "bin", "budget", "file", "module",
                "text", "handle", "path", "offset",
            ]
            .iter()
            .filter(|k| t.map_get(t.root(), k).is_some())
            .count(),
            _ => panic!("not a map"),
        }
    }

    #[test]
    fn eval_payload_round_trips() {
        let mut r = EvalRequest::new("Catalog.list_products()");
        assert_eq!(key_count(&encode_eval(&r)), 7);
        let f = Path::new("/p/lib/x.ex");
        r.file = Some(f);
        r.module = Some("Elixir.X");
        r.text = Some("defmodule X do end");
        let p = encode_eval(&r);
        assert_eq!(key_count(&p), 10);
        let t = TermTree::decode(&p).unwrap();
        assert_eq!(text(&t, t.map_get(t.root(), "module").unwrap()), "Elixir.X");
    }

    #[test]
    fn empty_paths_and_handle_lists_encode() {
        // `list(0)` is `[]` already: no stray NIL after it.
        let p = encode_eval_value(7, &[], 0, &ValueBounds::default());
        let t = TermTree::decode(&p).unwrap();
        assert!(t.list(t.map_get(t.root(), "path").unwrap()).is_empty());
        assert_eq!(key_count(&p), 7);
        let p = encode_eval_value(
            7,
            &[PathStep::Elem(1), PathStep::AtomKey("name".into())],
            3,
            &ValueBounds::default(),
        );
        let t = TermTree::decode(&p).unwrap();
        assert_eq!(t.list(t.map_get(t.root(), "path").unwrap()).len(), 2);
    }

    fn value_answer(preview: &str, masked: i64) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(8);
        w.atom("ok").bool(true);
        w.atom("value").list(3).int(1).int(2).int(3).nil();
        w.atom("truncated").bool(false);
        w.atom("masked").int(masked);
        w.atom("remaining").int(0);
        w.atom("preview").binary(preview.as_bytes());
        w.atom("handle").int(42);
        w.atom("us").int(120);
        w.finish()
    }

    #[test]
    fn decodes_values_and_errors() {
        let EvalOutcome::Value(v) = decode_eval(&value_answer("[1, 2, 3]", 0)).unwrap() else {
            panic!()
        };
        assert_eq!(
            (v.preview.as_str(), v.handle, v.masked),
            ("[1, 2, 3]", 42, false)
        );
        assert_eq!(v.run, Duration::from_micros(120));
        let EvalOutcome::Value(v) = decode_eval(&value_answer("*****", 1)).unwrap() else {
            panic!()
        };
        assert!(v.masked);

        let mut w = EtfWriter::new();
        w.map(5);
        w.atom("ok").bool(false);
        w.atom("kind").atom("syntax");
        w.atom("message").binary(b"syntax error before: ");
        w.atom("line").int(1);
        w.atom("column").int(4);
        let EvalOutcome::Error(e) = decode_eval(&w.finish()).unwrap() else {
            panic!()
        };
        assert_eq!(e.kind, EvalErrorKind::Syntax);
        assert_eq!((e.line, e.column), (Some(1), Some(4)));
    }

    fn page(rev: u64, state: &str, entries: &[(u64, Option<&str>)]) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(6);
        w.atom("id").int(1);
        w.atom("rev").int(rev as i64);
        w.atom("state").atom(state);
        w.atom("reason").atom(if state == "stopped" {
            "calls"
        } else {
            "undefined"
        });
        w.atom("calls").int(entries.len() as i64);
        w.atom("entries").list(entries.len() as u32);
        if !entries.is_empty() {
            for (seq, ret) in entries {
                w.map(7);
                w.atom("seq").int(*seq as i64);
                w.atom("pid").pid("nonode@nohost", 100 + *seq as u32, 0, 0);
                w.atom("mfa").tuple(3).atom("Elixir.C").atom("index").int(2);
                w.atom("args").binary(b"(%Plug.Conn{}, %{})");
                w.atom("caller").atom("undefined");
                match ret {
                    Some(r) => {
                        w.atom("result")
                            .tuple(2)
                            .atom("return")
                            .binary(r.as_bytes());
                    }
                    None => {
                        w.atom("result").atom("pending");
                    }
                }
                w.atom("us").int(90);
            }
            w.nil();
        }
        w.finish()
    }

    #[test]
    fn call_log_folds_pages_by_call_number() {
        let mut log = CallLog::new(1);
        assert_eq!(
            log.apply(decode_trace_page(&page(2, "running", &[(1, None), (2, None)])).unwrap()),
            2
        );
        assert!(!log.finished());
        // Call 1 returned, call 3 is new; the trace stopped.
        let p = decode_trace_page(&page(4, "stopped", &[(1, Some("%Plug.Conn{}")), (3, None)]))
            .unwrap();
        assert_eq!(p.reason, Some(StopReason::Calls));
        assert_eq!(log.apply(p), 1);
        assert_eq!(
            log.entries.iter().map(|e| e.seq).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert!(matches!(log.entries[0].result, CallResult::Returned(_)));
        assert!(matches!(log.entries[1].result, CallResult::Pending));
        assert_eq!(log.rev, 4);
        assert!(log.finished());
        assert_eq!(log.durations().len(), 1);
    }

    #[test]
    fn untrusted_grants_send_nothing() {
        let dir = std::env::temp_dir().join("iridis-live-untrusted");
        let _ = std::fs::create_dir_all(&dir);
        let mut store = ide_mix::TrustStore::in_memory();
        let grant = store.trust(&dir, None).unwrap();
        store.revoke(&dir).unwrap();
        assert!(matches!(trusted(&grant), Err(RuntimeError::Untrusted)));
    }
}
