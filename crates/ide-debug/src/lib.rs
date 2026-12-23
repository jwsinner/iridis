//! Debugger host session (ticket DBG-03): the IDE side of the BEAM debug engine's
//! protocol (`docs/debug-protocol.md`; ADRs 0493, 0525, 0530–0536).
//!
//! UI-independent core crate (tickets.md §4) and a hot crate (§3.4): nothing here runs on,
//! or waits on behalf of, the UI thread.
//!
//! - [`wire`]: method, event and error numbers; request payloads.
//! - [`decode`]: bounded, typed decoding of answers and events (ADR 0531).
//! - [`model`]: the breakpoint store keyed by file and line, the paused-process set
//!   (non-stop: any number of processes paused at once), and the immutable
//!   [`DebugSnapshot`](model::DebugSnapshot)s the session publishes.
//! - [`session`]: [`DebugSession`](session::DebugSession), the workers that own the model,
//!   drain the connection's DEBUG event lane, send requests and publish (ADR 0532).
//! - [`features`]: what the attached engine can do, from its `info` (ADR 0550).
//! - [`locate`]: an editor line → the VM's module, from the workspace index (ADR 0533).
//! - [`pattern`]: the Elixir patterns of message-scoped breakpoints (DBG-07, ADR 0601).
//!
//! The engine in the VM stays separable (ADR 0526): this crate talks to it only through
//! `ide-runtime`'s helper connection, whose channel adapter (`iridis_dbg_channel`) is the
//! only Erlang module that knows both.
//!
//! # Example
//!
//! ```no_run
//! use std::path::Path;
//! use ide_debug::session::{DebugSession, SessionConfig};
//! use ide_debug::wire::Scope;
//! # fn session(run: &mut ide_runtime::helper::RuntimeRun) -> Option<()> {
//! let debug = DebugSession::start(SessionConfig::default(), || { /* request a redraw */ })
//!     .ok()?;
//! debug.bind_session(run.session_mut()?).ok()?;
//! let file = Path::new("lib/shop_web/controllers/product_controller.ex");
//! debug.set_breakpoint(file, 7, "Elixir.ShopWeb.ProductController", Scope::Any).ok()?;
//! // Later, on the UI thread, when notified:
//! let snap = debug.snapshot();
//! for p in snap.paused.iter() {
//!     let top = &p.stop.frames.frames[0];
//!     let _vars = p.stop.frames.vars_of(top);
//! }
//! # Some(()) }
//! ```

pub mod decode;
pub mod features;
pub mod lines;
pub mod locate;
pub mod model;
pub mod pattern;
pub mod session;
pub mod wire;
