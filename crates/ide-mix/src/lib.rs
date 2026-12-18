//! Toolchain resolution, trust store, project probe, job queue and build coordination.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework. Every
//! toolchain process is started through [`ide_proc::Supervisor`] (ADR 0011), never through
//! `std::process::Command`, so the IDE's audit log sees everything.
//!
//! Implemented so far (ticket A-08):
//!
//! - [`toolchain::resolve`]: find `elixir`, `mix`, `iex`, `erl` by explicit paths, the
//!   inherited `PATH` (with `PATHEXT` on Windows), mise or asdf; resolve shims; read versions
//!   from files (untrusted, nothing spawned) or from the running toolchain (trusted); report
//!   problems as data ([`doctor`]).
//! - [`decl`]: static `.tool-versions` / `mise.toml` parsing, safe for untrusted projects.
//! - [`window`]: the supported toolchain window and the pinned Expert release, mirrored
//!   from `capabilities/matrix.toml`.
//! - [`toolchain::probe_elixir`]: the A-04 status-bar entry point, now backed by `resolve`.
//!
//! Decisions: ADR 0050 (window, Expert pin, Mix lock and JSON findings), ADR 0051
//! (resolution order, version managers, shims, login shell).

pub mod decl;
pub mod doctor;
pub mod env;
pub mod inspect;
pub mod manager;
pub mod probe;
mod run;
pub mod search;
pub mod toolchain;
pub mod version;
pub mod window;

#[cfg(test)]
mod testutil;

pub use doctor::{Problem, ProblemKind, Severity, ToolKind};
pub use env::HostEnv;
pub use toolchain::{
    ExplicitPaths, LoginShell, Method, MethodConfig, Request, Tool, Toolchain, Trust, Versions,
    resolve,
};
pub use version::{ElixirVersion, OtpVersion};
pub use window::{Cell, EXPERT, WINDOW, WindowStatus};
