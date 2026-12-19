//! The DEBUG protocol's numbers and request payloads (`docs/debug-protocol.md`, schema 1;
//! ADRs 0525, 0530).
//!
//! Requests are ETF maps with atom keys that already exist in the helper (it decodes with
//! `binary_to_term(_, [safe])`); module names and registered names travel as binaries,
//! never as atoms.

use ide_runtime::helper::PathStep;
use ide_runtime::helper::term::EtfWriter;

/// Request methods (`0x0301..=0x03FF`).
pub mod method {
    /// Attach and engine state (`info`).
    pub const DEBUG_INFO: u16 = 0x0301;
    /// Set (or re-scope) a line breakpoint.
    pub const BREAKPOINT_SET: u16 = 0x0302;
    /// Clear a line breakpoint by its requested line.
    pub const BREAKPOINT_CLEAR: u16 = 0x0303;
    /// All breakpoints.
    pub const BREAKPOINT_LIST: u16 = 0x0304;
    /// Resume one paused process.
    pub const CONTINUE: u16 = 0x0305;
    /// A paused process's frames, one frame with variables.
    pub const FRAMES: u16 = 0x0306;
    /// The paused processes.
    pub const PAUSED: u16 = 0x0307;
    /// Detach: resume everyone, restore modules, unregister.
    pub const DEBUG_DETACH: u16 = 0x0308;
    /// The IDE's "compiled" notice: re-check breakpoint modules now.
    pub const MODULES_CHANGED: u16 = 0x0309;
    /// Step a paused process over, into or out of its line (DBG-04).
    pub const STEP: u16 = 0x030A;
    /// Resume a paused process until it reaches a line (run to cursor, DBG-04).
    pub const RUN_TO: u16 = 0x030B;
    /// What a step into may instrument: the project root and opted-in packages (DBG-04).
    pub const STEP_OPTIONS: u16 = 0x030C;
    /// Evaluate expressions in a paused process's frame (DBG-05).
    pub const EVALUATE: u16 = 0x030D;
    /// A page or subterm of a variable or an evaluation result (DBG-05).
    pub const VALUE: u16 = 0x030E;
    /// Engine options: `evaluate` (the trust gate, DBG-05; ADR 0573).
    pub const DEBUG_OPTIONS: u16 = 0x030F;
    /// A process's mailbox page, links and monitors (DBG-07).
    pub const MAILBOX: u16 = 0x0320;
    /// Callers waiting in `GenServer.call` on paused processes (DBG-07).
    pub const CALLERS: u16 = 0x0321;
    /// Hold (suspend) or release a paused process's callers (DBG-07).
    pub const HOLD_CALLERS: u16 = 0x0322;
    /// Break on raise, raise notices, crash events (DBG-07).
    pub const BEAM_OPTIONS: u16 = 0x0323;
    /// Record the call history of processes (DBG-07).
    pub const HISTORY_START: u16 = 0x0324;
    /// Stop recording (DBG-07).
    pub const HISTORY_STOP: u16 = 0x0325;
    /// A page of a process's call history (DBG-07).
    pub const HISTORY: u16 = 0x0326;
    /// Set a breakpoint in a module the VM may not have yet, by name: a debug test run's
    /// breakpoints are sent while the VM boots, before Mix puts the project on the code
    /// path, and its test modules are compiled from `.exs` only when the run starts. Set
    /// at once when the module is found, else armed as soon as it is defined or the run's
    /// barrier finds it; answered like BREAKPOINT_SET (DBG-08, ADR 0611).
    pub const BREAKPOINT_SET_PENDING: u16 = 0x0340;
    /// Clear a breakpoint set with [`BREAKPOINT_SET_PENDING`], armed or not (DBG-08).
    pub const BREAKPOINT_CLEAR_PENDING: u16 = 0x0341;
    /// The IDE has sent every breakpoint it holds: a debug test run's first test may start
    /// (DBG-08, ADR 0611).
    pub const TEST_READY: u16 = 0x0342;
}

/// Event types (`0x0401..=0x04FF`).
pub mod event {
    /// A process stopped at a breakpoint.
    pub const STOPPED: u16 = 0x0401;
    /// A paused process was resumed.
    pub const RESUMED: u16 = 0x0402;
    /// A paused process exited.
    pub const PROCESS_EXITED: u16 = 0x0403;
    /// A breakpoint's resolution changed (a pending load finished, a module loaded or was
    /// re-instrumented).
    pub const BREAKPOINT_RESOLVED: u16 = 0x0404;
    /// Old code of a module still runs, so a load or restore waits.
    pub const INSTRUMENT_PENDING: u16 = 0x0405;
    /// A step into went on in another process (a GenServer handling the call, an Agent or
    /// Task running the fun), which stopped there (DBG-04).
    pub const STEP_CONTINUED: u16 = 0x0406;
    /// A step ended without a stop (cancelled by CONTINUE) (DBG-04).
    pub const STEP_ENDED: u16 = 0x0407;
    /// A log point's message (DBG-05).
    pub const LOG: u16 = 0x0408;
    /// A breakpoint's condition or log message failed (DBG-05).
    pub const BREAKPOINT_ERROR: u16 = 0x0409;
    /// An exception left an uninstrumented project function (DBG-07 raise notice).
    pub const RAISED: u16 = 0x0420;
    /// A project process crashed (DBG-07).
    pub const CRASHED: u16 = 0x0421;
    /// The call history stopped recording on its own (overload; DBG-07).
    pub const HISTORY_STOPPED: u16 = 0x0422;
}

/// Application error codes of the DEBUG methods (with the channel's own codes).
pub mod code {
    /// Module name not found on the code path (channel only).
    pub const NOT_FOUND: u16 = 0x8001;
    /// A pid of another node.
    pub const NOT_LOCAL: u16 = 0x8004;
    /// Malformed parameters, bad scope, too many breakpoints.
    pub const BAD_REQUEST: u16 = 0x8005;
    /// Another debugger holds the node's slot (detail `#{holder => Pid}`).
    pub const DEBUGGER_BUSY: u16 = 0x8007;
    /// The process is not paused.
    pub const NOT_PAUSED: u16 = 0x8008;
    /// A value's path no longer leads anywhere (VALUE).
    pub const STATE_CHANGED: u16 = 0x8006;
    /// Evaluation is off: the project is not trusted (DEBUG_OPTIONS; ADR 0573).
    pub const EVALUATION_OFF: u16 = 0x8009;
    /// No such value: the variable or result is gone, unavailable or too large (VALUE).
    pub const NO_VALUE: u16 = 0x800A;
}

/// The engine schema this crate decodes (`info`'s `schema`). Newer schemas are additive
/// within a major number (ADR 0104): unknown keys and events are ignored.
pub const SCHEMA: i64 = 1;

/// A process on the debugged node: the node by its index in the session's node table, the
/// rest as the VM numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProcId {
    /// Index of the node name in the session's node table.
    pub node: u16,
    /// Process number.
    pub id: u32,
    /// Serial.
    pub serial: u32,
    /// Node incarnation.
    pub creation: u32,
}

/// A step (DBG-04): what the process runs until it stops again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StepKind {
    /// To the next line of the current function or a caller; deeper calls (recursion
    /// included) run on.
    Over,
    /// Into the line's calls (project code, instrumented on the way; dependencies of
    /// opted-in packages), else as over; follows a GenServer call or a fun run by an Agent
    /// or a Task into that process.
    Into,
    /// To the next line of a caller.
    Out,
    /// To one line, at any depth.
    RunTo,
}

impl StepKind {
    /// The engine's name (an atom on the wire).
    pub fn name(self) -> &'static str {
        match self {
            StepKind::Over => "over",
            StepKind::Into => "into",
            StepKind::Out => "out",
            StepKind::RunTo => "run_to",
        }
    }

    /// The kind named `a`.
    pub fn from_name(a: &str) -> Option<StepKind> {
        match a {
            "over" => Some(StepKind::Over),
            "into" => Some(StepKind::Into),
            "out" => Some(StepKind::Out),
            "run_to" => Some(StepKind::RunTo),
            _ => None,
        }
    }
}

/// Which processes a breakpoint stops.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// Every process.
    #[default]
    Any,
    /// One local process.
    Process(ProcId),
    /// The process registered under this name at each hit (matched by text, never an atom).
    Name(Box<str>),
    /// One GenServer, and only while it handles a message matching an Elixir pattern
    /// (`{:add, _}`; [`crate::pattern`]), DBG-07. A pattern that does not parse is refused
    /// by the session before anything is sent.
    Message {
        /// The server.
        target: MessageTarget,
        /// The pattern's source.
        pattern: Box<str>,
    },
}

/// The process of a [`Scope::Message`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageTarget {
    /// One local process.
    Process(ProcId),
    /// The process registered under this name.
    Name(Box<str>),
}

/// The DBG-07 options ([`method::BEAM_OPTIONS`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeamOptions {
    /// Pause where an instrumented module raises.
    pub break_on_raise: bool,
    /// With break on raise: a notice when an exception leaves an uninstrumented project
    /// function.
    pub raise_notices: bool,
    /// A notice when a project process crashes.
    pub crash_events: bool,
}

impl Default for BeamOptions {
    /// The engine's defaults: crash events on, break on raise off.
    fn default() -> Self {
        BeamOptions {
            break_on_raise: false,
            raise_notices: true,
            crash_events: true,
        }
    }
}

/// When a breakpoint's hit count lets it stop (DBG-05; counted after its condition).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HitMode {
    /// From the n-th counted hit on.
    AtLeast,
    /// Only the n-th counted hit.
    Exactly,
    /// Every n-th counted hit.
    Every,
}

impl HitMode {
    /// The engine's name.
    pub fn name(self) -> &'static str {
        match self {
            HitMode::AtLeast => "ge",
            HitMode::Exactly => "eq",
            HitMode::Every => "every",
        }
    }

    /// The mode named `a`.
    pub fn from_name(a: &str) -> Option<HitMode> {
        match a {
            "ge" => Some(HitMode::AtLeast),
            "eq" => Some(HitMode::Exactly),
            "every" => Some(HitMode::Every),
            _ => None,
        }
    }
}

/// A breakpoint's hit count: `n` (≥ 1) with its mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HitCount {
    /// Mode.
    pub mode: HitMode,
    /// Count.
    pub n: u64,
}

/// Breakpoint options (DBG-05; ADR 0574). A condition and a log message are Elixir source
/// the engine evaluates in a separate process at each hit, only in trusted projects; a
/// breakpoint with a log message logs and never stops.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BreakpointOptions {
    /// Stop only when this expression is truthy (`user.id == 42`).
    pub condition: Option<Box<str>>,
    /// Stop only on these counted hits.
    pub hit_count: Option<HitCount>,
    /// Log this message instead of stopping; `#{expr}` interpolates.
    pub log_message: Option<Box<str>>,
}

impl BreakpointOptions {
    /// No option set: a plain breakpoint.
    pub fn is_empty(&self) -> bool {
        self.condition.is_none() && self.hit_count.is_none() && self.log_message.is_none()
    }

    /// A condition or a log message: code runs at each hit (trusted projects only).
    pub fn evaluates(&self) -> bool {
        self.condition.is_some() || self.log_message.is_some()
    }
}

/// Which value a VALUE request pages through (DBG-05).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ValueTarget {
    /// An evaluation result, by the engine's result id (kept while the process is paused).
    Result(u64),
    /// A variable of a frame.
    Var {
        /// Frame (`None`: the top frame).
        frame: Option<u32>,
        /// The Elixir name, as the frame lists it.
        name: Box<str>,
        /// For a macro's hygienic variable: the macro module (`Elixir.MyMacros`).
        macro_module: Option<Box<str>>,
    },
}

/// ETF writers for the request parameters. `node` is the text of the pid's node (the
/// session's node table resolves [`ProcId::node`]).
pub mod encode {
    use super::*;

    /// An empty parameter map (INFO, LIST, PAUSED, DETACH).
    pub fn empty() -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(0);
        w.finish()
    }

    /// BREAKPOINT_SET: `module` (`Elixir.Shop.Catalog`), `line`, `scope`.
    pub fn set_breakpoint(module: &str, line: u32, scope: &Scope, node: &str) -> Vec<u8> {
        let mut w = EtfWriter::new();
        let scoped = !matches!(scope, Scope::Any);
        w.map(if scoped { 3 } else { 2 });
        w.atom("module").binary(module.as_bytes());
        w.atom("line").int(i64::from(line));
        scope_param(&mut w, scope, node);
        w.finish()
    }

    /// The `scope` parameter (nothing for [`Scope::Any`]).
    fn scope_param(w: &mut EtfWriter, scope: &Scope, node: &str) {
        match scope {
            Scope::Any => {}
            Scope::Process(p) => {
                w.atom("scope");
                pid(w, node, *p);
            }
            Scope::Name(n) => {
                w.atom("scope").tuple(2).atom("name").binary(n.as_bytes());
            }
            Scope::Message { target, pattern } => {
                // {message, Target, Spec, Source}
                w.atom("scope").tuple(4).atom("message");
                match target {
                    MessageTarget::Process(p) => {
                        pid(w, node, *p);
                    }
                    MessageTarget::Name(n) => {
                        w.tuple(2).atom("name").binary(n.as_bytes());
                    }
                }
                match crate::pattern::parse(pattern) {
                    Ok(p) => p.encode(w),
                    Err(_) => {
                        w.atom("any");
                    }
                }
                w.binary(pattern.as_bytes());
            }
        }
    }

    /// BREAKPOINT_CLEAR: `module`, `line` (the requested line).
    pub fn clear_breakpoint(module: &str, line: u32) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(2);
        w.atom("module").binary(module.as_bytes());
        w.atom("line").int(i64::from(line));
        w.finish()
    }

    /// CONTINUE: `pid`.
    pub fn continue_process(node: &str, p: ProcId) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(1);
        w.atom("pid");
        pid(&mut w, node, p);
        w.finish()
    }

    /// FRAMES: `pid`, `frame` (`None`: the top frame).
    pub fn frames(node: &str, p: ProcId, frame: Option<u32>) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(if frame.is_some() { 2 } else { 1 });
        w.atom("pid");
        pid(&mut w, node, p);
        if let Some(f) = frame {
            w.atom("frame").int(i64::from(f));
        }
        w.finish()
    }

    /// MODULES_CHANGED: `modules` (`None`: all breakpoint modules).
    pub fn modules_changed(modules: Option<&[&str]>) -> Vec<u8> {
        let mut w = EtfWriter::new();
        match modules {
            None => {
                w.map(0);
            }
            Some(ms) => {
                w.map(1);
                w.atom("modules").list(ms.len() as u32);
                for m in ms {
                    w.binary(m.as_bytes());
                }
                if !ms.is_empty() {
                    w.nil();
                }
            }
        }
        w.finish()
    }

    /// STEP: `pid`, `kind` (`over`, `into`, `out`; [`StepKind::RunTo`] is [`run_to`]).
    pub fn step(node: &str, p: ProcId, kind: StepKind) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(2);
        w.atom("pid");
        pid(&mut w, node, p);
        w.atom("kind").atom(kind.name());
        w.finish()
    }

    /// RUN_TO: `pid`, `module`, `line`.
    pub fn run_to(node: &str, p: ProcId, module: &str, line: u32) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(3);
        w.atom("pid");
        pid(&mut w, node, p);
        w.atom("module").binary(module.as_bytes());
        w.atom("line").int(i64::from(line));
        w.finish()
    }

    /// STEP_OPTIONS: `project_root` (omitted: the VM's working directory) and `packages`
    /// (dependency application names a step into may enter).
    pub fn step_options(project_root: Option<&str>, packages: &[&str]) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(if project_root.is_some() { 2 } else { 1 });
        if let Some(r) = project_root {
            w.atom("project_root").binary(r.as_bytes());
        }
        w.atom("packages").list(packages.len() as u32);
        for p in packages {
            w.binary(p.as_bytes());
        }
        if !packages.is_empty() {
            w.nil();
        }
        w.finish()
    }

    /// BREAKPOINT_SET with options (DBG-05): `condition`, `log`, `hit_count`, `hit_mode`.
    pub fn set_breakpoint_with(
        module: &str,
        line: u32,
        scope: &Scope,
        node: &str,
        o: &BreakpointOptions,
    ) -> Vec<u8> {
        let mut w = EtfWriter::new();
        let scoped = !matches!(scope, Scope::Any);
        let n = 2
            + u32::from(scoped)
            + u32::from(o.condition.is_some())
            + u32::from(o.log_message.is_some())
            + 2 * u32::from(o.hit_count.is_some());
        w.map(n);
        w.atom("module").binary(module.as_bytes());
        w.atom("line").int(i64::from(line));
        scope_param(&mut w, scope, node);
        if let Some(c) = &o.condition {
            w.atom("condition").binary(c.as_bytes());
        }
        if let Some(l) = &o.log_message {
            w.atom("log").binary(l.as_bytes());
        }
        if let Some(h) = o.hit_count {
            w.atom("hit_count").int(h.n.min(1 << 39) as i64);
            w.atom("hit_mode").atom(h.mode.name());
        }
        w.finish()
    }

    /// EVALUATE: `pid`, `frame` (omitted: the top frame), `exprs`, `timeout_ms`.
    pub fn evaluate(
        node: &str,
        p: ProcId,
        frame: Option<u32>,
        exprs: &[&str],
        timeout_ms: u32,
    ) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(3 + u32::from(frame.is_some()));
        w.atom("pid");
        pid(&mut w, node, p);
        if let Some(f) = frame {
            w.atom("frame").int(i64::from(f));
        }
        w.atom("exprs").list(exprs.len() as u32);
        for e in exprs {
            w.binary(e.as_bytes());
        }
        if !exprs.is_empty() {
            w.nil();
        }
        w.atom("timeout_ms").int(i64::from(timeout_ms.max(1)));
        w.finish()
    }

    /// VALUE: `pid`, the target (`result`, or `name` with `frame` and `macro`), `path`
    /// (TermView steps), `offset` (a page from that element), `elems` (elements per page).
    pub fn value(
        node: &str,
        p: ProcId,
        target: &ValueTarget,
        path: &[PathStep],
        offset: u64,
        elems: u32,
    ) -> Vec<u8> {
        let mut w = EtfWriter::new();
        let t = match target {
            ValueTarget::Result(_) => 1,
            ValueTarget::Var {
                frame,
                macro_module,
                ..
            } => 1 + u32::from(frame.is_some()) + u32::from(macro_module.is_some()),
        };
        w.map(1 + t + 3);
        w.atom("pid");
        pid(&mut w, node, p);
        match target {
            ValueTarget::Result(id) => {
                w.atom("result").int((*id).min(i64::MAX as u64) as i64);
            }
            ValueTarget::Var {
                frame,
                name,
                macro_module,
            } => {
                w.atom("name").binary(name.as_bytes());
                if let Some(f) = frame {
                    w.atom("frame").int(i64::from(*f));
                }
                if let Some(m) = macro_module {
                    w.atom("macro").binary(m.as_bytes());
                }
            }
        }
        w.atom("path").list(path.len() as u32);
        for s in path {
            s.write(&mut w);
        }
        if !path.is_empty() {
            w.nil();
        }
        w.atom("offset").int(offset.min(i64::MAX as u64) as i64);
        w.atom("elems").int(i64::from(elems.max(1)));
        w.finish()
    }

    /// DEBUG_OPTIONS: `evaluate` (the trust gate).
    pub fn debug_options(evaluate: bool) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(1);
        w.atom("evaluate").bool(evaluate);
        w.finish()
    }

    /// MAILBOX: `pid`, `offset`, `limit` (≤ 500).
    pub fn mailbox(node: &str, p: ProcId, offset: u32, limit: u32) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(3);
        w.atom("pid");
        pid(&mut w, node, p);
        w.atom("offset").int(i64::from(offset));
        w.atom("limit").int(i64::from(limit.clamp(1, 500)));
        w.finish()
    }

    /// CALLERS: `pids` (≤ 64), each with its node's text.
    pub fn callers(pids: &[(&str, ProcId)]) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(1);
        pid_list(&mut w, "pids", pids);
        w.finish()
    }

    /// HOLD_CALLERS: `pid`, `hold`.
    pub fn hold_callers(node: &str, p: ProcId, hold: bool) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(2);
        w.atom("pid");
        pid(&mut w, node, p);
        w.atom("hold").bool(hold);
        w.finish()
    }

    /// BEAM_OPTIONS: `break_on_raise`, `raise_notices`, `crash_events`.
    pub fn beam_options(o: BeamOptions) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(3);
        w.atom("break_on_raise").bool(o.break_on_raise);
        w.atom("raise_notices").bool(o.raise_notices);
        w.atom("crash_events").bool(o.crash_events);
        w.finish()
    }

    /// HISTORY_START: `pids` (≤ 16).
    pub fn history_start(pids: &[(&str, ProcId)]) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(1);
        pid_list(&mut w, "pids", pids);
        w.finish()
    }

    /// HISTORY_STOP: `pids` (`None`: all).
    pub fn history_stop(pids: Option<&[(&str, ProcId)]>) -> Vec<u8> {
        let mut w = EtfWriter::new();
        match pids {
            None => {
                w.map(0);
            }
            Some(ps) => {
                w.map(1);
                pid_list(&mut w, "pids", ps);
            }
        }
        w.finish()
    }

    /// HISTORY: `pid`, `before` (a sequence number; `None`: the latest events), `limit`.
    pub fn history(node: &str, p: ProcId, before: Option<u64>, limit: u32) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.map(if before.is_some() { 3 } else { 2 });
        w.atom("pid");
        pid(&mut w, node, p);
        if let Some(b) = before {
            w.atom("before").int(b.min(i64::MAX as u64) as i64);
        }
        w.atom("limit").int(i64::from(limit.clamp(1, 500)));
        w.finish()
    }

    fn pid_list(w: &mut EtfWriter, key: &str, pids: &[(&str, ProcId)]) {
        w.atom(key).list(pids.len() as u32);
        for (node, p) in pids {
            pid(w, node, *p);
        }
        if !pids.is_empty() {
            w.nil();
        }
    }

    fn pid(w: &mut EtfWriter, node: &str, p: ProcId) {
        w.pid(node, p.id, p.serial, p.creation);
    }
}
