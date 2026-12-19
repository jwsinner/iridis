//! The DEBUG protocol's numbers and request payloads (`docs/debug-protocol.md`, schema 1;
//! ADRs 0525, 0530).
//!
//! Requests are ETF maps with atom keys that already exist in the helper (it decodes with
//! `binary_to_term(_, [safe])`); module names and registered names travel as binaries,
//! never as atoms.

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every process.
    Any,
    /// One local process.
    Process(ProcId),
    /// The process registered under this name at each hit (matched by text, never an atom).
    Name(Box<str>),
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
        match scope {
            Scope::Any => {}
            Scope::Process(p) => {
                w.atom("scope");
                pid(&mut w, node, *p);
            }
            Scope::Name(n) => {
                w.atom("scope").tuple(2).atom("name").binary(n.as_bytes());
            }
        }
        w.finish()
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

    fn pid(w: &mut EtfWriter, node: &str, p: ProcId) {
        w.pid(node, p.id, p.serial, p.creation);
    }
}
