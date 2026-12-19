//! Bounded decoding of the BEAM-only answers and events (DBG-07; `docs/debug-protocol.md`,
//! "BEAM-only"): mailboxes, callers, holds, options, the call history, raise notices and
//! crash events. Same rules as the rest of [`crate::decode`]: limits first, unknown keys
//! ignored, strings in one [`Text`] per message.

use ide_runtime::helper::{NodeId, Term};

use super::{Ctx, DecodeError, Limits, Mfa, Text, TextRef, WirePid, tree};

/// Messages kept per MAILBOX page, events per HISTORY page or crash (the engine sends
/// ≤ 500 and ≤ 200).
pub const MAX_PAGE: usize = 500;
/// Stack entries kept per crash (the engine sends ≤ 32).
pub const MAX_STACK: usize = 64;

/// The class of a raise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaiseClass {
    /// `raise`, `:erlang.error`.
    Error,
    /// `throw`.
    Throw,
    /// `exit`.
    Exit,
}

impl RaiseClass {
    fn from_atom(a: Option<&str>) -> RaiseClass {
        match a {
            Some("throw") => RaiseClass::Throw,
            Some("exit") => RaiseClass::Exit,
            _ => RaiseClass::Error,
        }
    }

    /// The Elixir word for it.
    pub fn name(self) -> &'static str {
        match self {
            RaiseClass::Error => "error",
            RaiseClass::Throw => "throw",
            RaiseClass::Exit => "exit",
        }
    }
}

/// What a process stopped at a raise is about to raise ([`super::StopReason::Raise`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RaiseInfo {
    /// Class.
    pub class: RaiseClass,
    /// The exception's module (`Elixir.ArgumentError`) or the reason's tag.
    pub kind: Option<TextRef>,
    /// The exception's `message` field, when it is a string.
    pub message: Option<TextRef>,
    /// A preview of the reason.
    pub preview: TextRef,
    /// The handler that will catch it: the first frame below with a `try`/`catch`.
    pub caught_by: Option<(Mfa, Option<u32>)>,
}

/// What a mailbox message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    /// `GenServer.call` (`$gen_call`).
    Call,
    /// `GenServer.cast` (`$gen_cast`).
    Cast,
    /// A `:sys` message.
    System,
    /// An exit signal received as a message (`trap_exit`).
    Exit,
    /// A monitor's `:DOWN`.
    Down,
    /// An I/O request.
    Io,
    /// A timer message (`:erlang.start_timer`).
    Timer,
    /// Anything else (`handle_info`).
    Info,
}

impl MessageKind {
    fn from_atom(a: Option<&str>) -> MessageKind {
        match a {
            Some("call") => MessageKind::Call,
            Some("cast") => MessageKind::Cast,
            Some("system") => MessageKind::System,
            Some("exit") => MessageKind::Exit,
            Some("down") => MessageKind::Down,
            Some("io") => MessageKind::Io,
            Some("timer") => MessageKind::Timer,
            _ => MessageKind::Info,
        }
    }

    /// A short label (`call`, `cast`, `info`...).
    pub fn label(self) -> &'static str {
        match self {
            MessageKind::Call => "call",
            MessageKind::Cast => "cast",
            MessageKind::System => "system",
            MessageKind::Exit => "exit",
            MessageKind::Down => "down",
            MessageKind::Io => "io",
            MessageKind::Timer => "timer",
            MessageKind::Info => "info",
        }
    }
}

/// One queued message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailMessage {
    /// Position in the queue (0: next to be received).
    pub index: u64,
    /// What it is.
    pub kind: MessageKind,
    /// Who sent it, when the message says (calls, system messages, exits, DOWNs, I/O).
    pub from: Option<WirePid>,
    /// A preview: the request of a call, cast or system message, the reason of an exit or
    /// DOWN, else the message.
    pub preview: TextRef,
}

/// A MAILBOX answer.
#[derive(Clone, Debug)]
pub struct MailboxMsg {
    /// Strings.
    pub text: Text,
    /// The process.
    pub pid: WirePid,
    /// Messages queued.
    pub total: u64,
    /// The page's first index.
    pub offset: u64,
    /// The page.
    pub messages: Vec<MailMessage>,
    /// The queue was read (false: too long to copy; only `total` is known).
    pub read: bool,
    /// Its registered name.
    pub registered_name: Option<TextRef>,
    /// Linked processes.
    pub links: Vec<WirePid>,
    /// Linked ports.
    pub ports: u64,
    /// Processes it monitors.
    pub monitors: Vec<WirePid>,
    /// Names it monitors.
    pub monitor_names: Vec<TextRef>,
    /// Processes monitoring it.
    pub monitored_by: Vec<WirePid>,
    /// It traps exits.
    pub trap_exit: bool,
    /// `waiting`, `running`, `suspended`...
    pub status: TextRef,
    /// The host's limits cut something.
    pub truncated: bool,
}

/// A caller's timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallTimeout {
    /// Milliseconds (5,000 by default).
    Ms(u64),
    /// `:infinity`.
    Infinity,
    /// Not readable.
    Unknown,
}

/// A process waiting in `GenServer.call` on a paused one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallerWire {
    /// The caller.
    pub pid: WirePid,
    /// Its registered name.
    pub registered_name: Option<TextRef>,
    /// What it was started as.
    pub initial_call: Option<Mfa>,
    /// Its call's timeout.
    pub timeout: CallTimeout,
    /// How long it has waited (ms): exact when the call arrived after the pause, else the
    /// time since the pause (a lower bound).
    pub waited_ms: Option<u64>,
    /// `waited_ms` is exact.
    pub exact: bool,
    /// Its request is in the server's mailbox (false: being handled, the call that hit the
    /// breakpoint).
    pub queued: bool,
    /// A preview of its request.
    pub request: Option<TextRef>,
    /// Held (suspended) by the debugger.
    pub held: bool,
    /// `timeout - waited` (ms); negative: it would have timed out already.
    pub remaining_ms: Option<i64>,
}

/// One paused server's callers in a CALLERS answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerCallers {
    /// The server.
    pub pid: WirePid,
    /// Since the pause (ms); `None`: it is not paused.
    pub paused_ms: Option<u64>,
    /// Its callers are held.
    pub hold: bool,
    /// `callers[start..end]` of the answer, soonest to time out first.
    pub callers: (u32, u32),
}

/// A CALLERS answer.
#[derive(Clone, Debug)]
pub struct CallersMsg {
    /// Strings.
    pub text: Text,
    /// Servers.
    pub servers: Vec<ServerCallers>,
    /// All callers.
    pub callers: Vec<CallerWire>,
}

impl CallersMsg {
    /// The callers of `s`.
    pub fn callers_of(&self, s: &ServerCallers) -> &[CallerWire] {
        self.callers
            .get(s.callers.0 as usize..s.callers.1 as usize)
            .unwrap_or(&[])
    }
}

/// A HOLD_CALLERS answer.
#[derive(Clone, Debug)]
pub struct HoldMsg {
    /// Strings.
    pub text: Text,
    /// The server.
    pub pid: WirePid,
    /// Holding.
    pub hold: bool,
    /// Callers held now.
    pub held: Vec<WirePid>,
}

/// A BEAM_OPTIONS answer: the options in effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionsMsg {
    /// The options.
    pub options: crate::wire::BeamOptions,
}

/// A HISTORY_START or HISTORY_STOP answer.
#[derive(Clone, Debug)]
pub struct RecordingMsg {
    /// Strings.
    pub text: Text,
    /// Processes recorded now.
    pub recording: Vec<WirePid>,
    /// HISTORY_START: project modules traced.
    pub modules: u64,
    /// HISTORY_START: the engine's setup time (µs).
    pub setup_us: u64,
}

/// What a history event is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryKind {
    /// A call, with its arguments.
    Call,
    /// A return, with its value.
    Return,
    /// An exception left the function.
    Exception,
}

/// One event of a call history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryEvent {
    /// Sequence number (1, 2, ... per process).
    pub seq: u64,
    /// The VM's monotonic time (ns).
    pub t_ns: i64,
    /// Call, return or exception.
    pub kind: HistoryKind,
    /// The function.
    pub mfa: Mfa,
    /// Call depth (best effort: loops by tail call are traced for calls only).
    pub depth: u32,
    /// Arguments `(a, b)`, the value, or `class reason`.
    pub preview: TextRef,
}

/// A HISTORY answer.
#[derive(Clone, Debug)]
pub struct HistoryPage {
    /// Strings.
    pub text: Text,
    /// The process.
    pub pid: WirePid,
    /// Events recorded so far.
    pub total: u64,
    /// Still recording.
    pub recording: bool,
    /// Older events are kept than this page holds.
    pub more: bool,
    /// The page, oldest first.
    pub events: Vec<HistoryEvent>,
}

/// A RAISED event: an exception left an uninstrumented project function.
#[derive(Clone, Debug)]
pub struct RaisedMsg {
    /// Strings.
    pub text: Text,
    /// The process.
    pub pid: WirePid,
    /// The function it left (the raise is there or below).
    pub mfa: Option<Mfa>,
    /// Class.
    pub class: RaiseClass,
    /// The exception's module or the reason's tag.
    pub kind: Option<TextRef>,
    /// The exception's `message`, when it is a string.
    pub message: Option<TextRef>,
    /// A preview of the reason.
    pub preview: TextRef,
    /// The process's registered name.
    pub registered_name: Option<TextRef>,
    /// `os:system_time(nanosecond)`.
    pub t_ns: Option<i64>,
}

/// One entry of a crash's stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackEntry {
    /// The function.
    pub mfa: Option<Mfa>,
    /// Its source file, as compiled.
    pub file: Option<TextRef>,
    /// Line.
    pub line: Option<u32>,
}

/// A CRASHED event: a project process ended with a non-normal reason.
#[derive(Clone, Debug)]
pub struct CrashedMsg {
    /// Strings.
    pub text: Text,
    /// The process (dead).
    pub pid: WirePid,
    /// Its registered name.
    pub registered_name: Option<TextRef>,
    /// What it was started as.
    pub initial_call: Option<Mfa>,
    /// Class.
    pub class: RaiseClass,
    /// The exception's module or the reason's tag.
    pub kind: Option<TextRef>,
    /// The exception's `message`, when it is a string.
    pub message: Option<TextRef>,
    /// A preview of the reason.
    pub reason: TextRef,
    /// The stack at the crash, top first.
    pub stack: Vec<StackEntry>,
    /// A preview of the message it was handling (GenServers).
    pub last_message: Option<TextRef>,
    /// The end of its call history, when it was recorded (oldest first).
    pub history: Vec<HistoryEvent>,
    /// Events recorded in all.
    pub history_total: u64,
    /// `os:system_time(nanosecond)`.
    pub t_ns: Option<i64>,
}

/// A HISTORY_STOPPED event.
#[derive(Clone, Debug)]
pub struct HistoryStoppedMsg {
    /// Strings.
    pub text: Text,
    /// The processes no longer recorded.
    pub pids: Vec<WirePid>,
    /// Why (`overload`).
    pub reason: TextRef,
    /// Events a second when it stopped.
    pub rate: u64,
}

// ---------------------------------------------------------------------------------------
// Entry points

/// Decodes a MAILBOX answer.
pub fn mailbox(payload: &[u8], lim: &Limits) -> Result<MailboxMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let messages = match t.map_get(r, "messages") {
        Some(l) => d.page(l, MAX_PAGE, |d, m| {
            Ok(MailMessage {
                index: d.u64_or(m, "index", 0),
                kind: MessageKind::from_atom(d.t.map_get(m, "kind").and_then(|n| d.t.as_atom(n))),
                from: d.t.map_get(m, "from").and_then(|n| d.pid(n)),
                preview: d.text_of(m, "preview"),
            })
        })?,
        None => Vec::new(),
    };
    let registered_name = d.atom_opt(r, "registered_name");
    let links = d.pids(r, "links");
    let monitors = d.pids(r, "monitors");
    let monitored_by = d.pids(r, "monitored_by");
    let monitor_names = match t.map_get(r, "monitor_names") {
        Some(l) => d.page(l, d.lim.max_list, |d, n| Ok(d.string(n)))?,
        None => Vec::new(),
    };
    let status = d.text_of(r, "status");
    Ok(MailboxMsg {
        pid,
        total: d.u64_or(r, "total", 0),
        offset: d.u64_or(r, "offset", 0),
        messages,
        read: d.bool_or(r, "read", true),
        registered_name,
        links,
        ports: d.u64_or(r, "ports", 0),
        monitors,
        monitor_names,
        monitored_by,
        trap_exit: d.bool_or(r, "trap_exit", false),
        status,
        truncated: d.truncated,
        text: d.text,
    })
}

/// Decodes a CALLERS answer.
pub fn callers(payload: &[u8], lim: &Limits) -> Result<CallersMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let l = t
        .map_get(r, "servers")
        .ok_or(DecodeError::Shape("servers"))?;
    let mut all = Vec::new();
    let servers = d.page(l, 64, |d, s| {
        let pid =
            d.t.map_get(s, "pid")
                .and_then(|n| d.pid(n))
                .ok_or(DecodeError::Shape("server pid"))?;
        let start = all.len() as u32;
        if let Some(cl) = d.t.map_get(s, "callers") {
            let cs = d.page(cl, d.lim.max_list, |d, c| d.caller(c))?;
            all.extend(cs);
        }
        Ok(ServerCallers {
            pid,
            paused_ms: d.u64_opt(s, "paused_ms"),
            hold: d.bool_or(s, "hold", false),
            callers: (start, all.len() as u32),
        })
    })?;
    Ok(CallersMsg {
        servers,
        callers: all,
        text: d.text,
    })
}

/// Decodes a HOLD_CALLERS answer.
pub fn hold(payload: &[u8], lim: &Limits) -> Result<HoldMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let held = d.pids(r, "held");
    Ok(HoldMsg {
        pid,
        hold: d.bool_or(r, "hold", false),
        held,
        text: d.text,
    })
}

/// Decodes a BEAM_OPTIONS answer.
pub fn options(payload: &[u8], lim: &Limits) -> Result<OptionsMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let d = Ctx::new(&t, lim);
    let def = crate::wire::BeamOptions::default();
    Ok(OptionsMsg {
        options: crate::wire::BeamOptions {
            break_on_raise: d.bool_or(r, "break_on_raise", def.break_on_raise),
            raise_notices: d.bool_or(r, "raise_notices", def.raise_notices),
            crash_events: d.bool_or(r, "crash_events", def.crash_events),
        },
    })
}

/// Decodes a HISTORY_START or HISTORY_STOP answer.
pub fn recording(payload: &[u8], lim: &Limits) -> Result<RecordingMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let recording = d.pids(r, "recording");
    Ok(RecordingMsg {
        recording,
        modules: d.u64_or(r, "modules", 0),
        setup_us: d.u64_or(r, "setup_us", 0),
        text: d.text,
    })
}

/// Decodes a HISTORY answer.
pub fn history(payload: &[u8], lim: &Limits) -> Result<HistoryPage, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let events = match t.map_get(r, "events") {
        Some(l) => d.page(l, MAX_PAGE, |d, e| d.history_event(e))?,
        None => Vec::new(),
    };
    Ok(HistoryPage {
        pid,
        total: d.u64_or(r, "total", 0),
        recording: d.bool_or(r, "recording", false),
        more: d.bool_or(r, "more", false),
        events,
        text: d.text,
    })
}

/// Decodes a RAISED event.
pub fn raised(payload: &[u8], lim: &Limits) -> Result<RaisedMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let mfa = t.map_get(r, "mfa").and_then(|n| d.mfa(n));
    Ok(RaisedMsg {
        pid,
        mfa,
        class: RaiseClass::from_atom(t.map_get(r, "class").and_then(|n| t.as_atom(n))),
        kind: d.text_opt(r, "kind"),
        message: d.text_opt(r, "message"),
        preview: d.text_of(r, "preview"),
        registered_name: d.atom_opt(r, "registered_name"),
        t_ns: d.i64_opt(r, "t"),
        text: d.text,
    })
}

/// Decodes a CRASHED event.
pub fn crashed(payload: &[u8], lim: &Limits) -> Result<CrashedMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pid = t
        .map_get(r, "pid")
        .and_then(|n| d.pid(n))
        .ok_or(DecodeError::Shape("pid"))?;
    let stack = match t.map_get(r, "stack") {
        Some(l) => d.page(l, MAX_STACK, |d, e| {
            Ok(StackEntry {
                mfa: d.t.map_get(e, "mfa").and_then(|n| d.mfa(n)),
                file: d.text_opt(e, "file"),
                line: d.line(e, "line"),
            })
        })?,
        None => Vec::new(),
    };
    let history = match t.map_get(r, "history") {
        Some(l) => d.page(l, MAX_PAGE, |d, e| d.history_event(e))?,
        None => Vec::new(),
    };
    Ok(CrashedMsg {
        pid,
        registered_name: d.atom_opt(r, "registered_name"),
        initial_call: t.map_get(r, "initial_call").and_then(|n| d.mfa(n)),
        class: RaiseClass::from_atom(t.map_get(r, "class").and_then(|n| t.as_atom(n))),
        kind: d.text_opt(r, "kind"),
        message: d.text_opt(r, "message"),
        reason: d.text_of(r, "reason"),
        stack,
        last_message: d.text_opt(r, "last_message"),
        history,
        history_total: d.u64_or(r, "history_total", 0),
        t_ns: d.i64_opt(r, "t"),
        text: d.text,
    })
}

/// Decodes a HISTORY_STOPPED event.
pub fn history_stopped(payload: &[u8], lim: &Limits) -> Result<HistoryStoppedMsg, DecodeError> {
    let t = tree(payload, lim)?;
    let r = t.root();
    let mut d = Ctx::new(&t, lim);
    let pids = d.pids(r, "pids");
    Ok(HistoryStoppedMsg {
        pids,
        reason: d.text_of(r, "reason"),
        rate: d.u64_or(r, "rate", 0),
        text: d.text,
    })
}

// ---------------------------------------------------------------------------------------
// Internals

impl Ctx<'_> {
    /// The elements of the list at `l`, at most `max`, each decoded by `f`.
    fn page<T>(
        &mut self,
        l: NodeId,
        max: usize,
        mut f: impl FnMut(&mut Self, NodeId) -> Result<T, DecodeError>,
    ) -> Result<Vec<T>, DecodeError> {
        let t = self.t;
        let Term::List { omitted, .. } = t.get(l) else {
            return Err(DecodeError::Shape("expected a list"));
        };
        let elems = t.list(l);
        let keep = elems.len().min(max).min(self.lim.max_list);
        if keep < elems.len() || omitted > 0 {
            self.truncated = true;
        }
        let mut out = Vec::with_capacity(keep);
        for &e in &elems[..keep] {
            if !matches!(
                t.get(e),
                Term::Map { .. } | Term::Binary { .. } | Term::Atom(_)
            ) {
                return Err(DecodeError::Shape("unexpected list element"));
            }
            out.push(f(self, e)?);
        }
        Ok(out)
    }

    /// The pids of the list under `k` (other elements skipped).
    fn pids(&mut self, m: NodeId, k: &str) -> Vec<WirePid> {
        let t = self.t;
        let Some(l) = t.map_get(m, k) else {
            return Vec::new();
        };
        if !matches!(t.get(l), Term::List { .. }) {
            return Vec::new();
        }
        let elems = t.list(l);
        let keep = elems.len().min(self.lim.max_list);
        if keep < elems.len() {
            self.truncated = true;
        }
        let mut out = Vec::with_capacity(keep.min(64));
        for &e in &elems[..keep] {
            if let Some(p) = self.pid(e) {
                out.push(p);
            }
        }
        out
    }

    /// A binary (or atom) under `k`, empty when missing.
    fn text_of(&mut self, m: NodeId, k: &str) -> TextRef {
        match self.t.map_get(m, k) {
            Some(n) => self.string(n),
            None => TextRef::default(),
        }
    }

    /// A binary under `k`; `undefined` and other atoms are none.
    fn text_opt(&mut self, m: NodeId, k: &str) -> Option<TextRef> {
        let n = self.t.map_get(m, k)?;
        match self.t.get(n) {
            Term::Binary { .. } => Some(self.string(n)),
            _ => None,
        }
    }

    /// An atom under `k` other than `undefined`.
    fn atom_opt(&mut self, m: NodeId, k: &str) -> Option<TextRef> {
        let a = self
            .t
            .map_get(m, k)
            .and_then(|n| self.t.as_atom(n))
            .filter(|a| *a != "undefined")?;
        Some(self.push(a.as_bytes()))
    }

    fn u64_opt(&self, m: NodeId, k: &str) -> Option<u64> {
        self.t
            .map_get(m, k)
            .and_then(|n| self.t.as_int(n))
            .map(|i| i.max(0) as u64)
    }

    fn caller(&mut self, c: NodeId) -> Result<CallerWire, DecodeError> {
        let t = self.t;
        let pid = t
            .map_get(c, "pid")
            .and_then(|n| self.pid(n))
            .ok_or(DecodeError::Shape("caller pid"))?;
        let timeout = match t.map_get(c, "timeout_ms") {
            Some(n) => match (t.as_int(n), t.as_atom(n)) {
                (Some(i), _) => CallTimeout::Ms(i.max(0) as u64),
                (None, Some("infinity")) => CallTimeout::Infinity,
                _ => CallTimeout::Unknown,
            },
            None => CallTimeout::Unknown,
        };
        Ok(CallerWire {
            pid,
            registered_name: self.atom_opt(c, "registered_name"),
            initial_call: t.map_get(c, "initial_call").and_then(|n| self.mfa(n)),
            timeout,
            waited_ms: self.u64_opt(c, "waited_ms"),
            exact: self.bool_or(c, "exact", false),
            queued: self.bool_or(c, "queued", false),
            request: self.text_opt(c, "request"),
            held: self.bool_or(c, "held", false),
            remaining_ms: self.i64_opt(c, "remaining_ms"),
        })
    }

    fn history_event(&mut self, e: NodeId) -> Result<HistoryEvent, DecodeError> {
        let t = self.t;
        let kind = match t.map_get(e, "kind").and_then(|n| t.as_atom(n)) {
            Some("call") => HistoryKind::Call,
            Some("return") => HistoryKind::Return,
            Some("exception") => HistoryKind::Exception,
            _ => return Err(DecodeError::Shape("history kind")),
        };
        let mfa = t
            .map_get(e, "mfa")
            .and_then(|n| self.mfa(n))
            .ok_or(DecodeError::Shape("history mfa"))?;
        Ok(HistoryEvent {
            seq: self.u64_or(e, "seq", 0),
            t_ns: self.i64_opt(e, "t").unwrap_or(0),
            kind,
            mfa,
            depth: self.u64_or(e, "depth", 0).min(u64::from(u32::MAX)) as u32,
            preview: self.text_of(e, "preview"),
        })
    }

    /// The `raise` map of a stop.
    pub(super) fn raise_info(&mut self, r: NodeId) -> RaiseInfo {
        let t = self.t;
        let caught_by = match t.map_get(r, "caught_by") {
            Some(c) if matches!(t.get(c), Term::Map { .. }) => t
                .map_get(c, "mfa")
                .and_then(|n| self.mfa(n))
                .map(|m| (m, self.line(c, "line"))),
            _ => None,
        };
        RaiseInfo {
            class: RaiseClass::from_atom(t.map_get(r, "class").and_then(|n| t.as_atom(n))),
            kind: self.text_opt(r, "kind"),
            message: self.text_opt(r, "message"),
            preview: self.text_of(r, "preview"),
            caught_by,
        }
    }
}
