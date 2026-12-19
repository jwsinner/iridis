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

    fn pid(w: &mut EtfWriter, node: &str, p: ProcId) {
        w.pid(node, p.id, p.serial, p.creation);
    }
}
