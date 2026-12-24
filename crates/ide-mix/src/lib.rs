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
//! Tickets C-01 and C-02:
//!
//! - [`trust`]: the trust store and the [`TrustedProject`] token every executing operation
//!   requires; an untrusted project runs nothing (G9).
//! - [`project`]: the application model: provisional from files ([`project::files`]),
//!   probed by Mix in trusted projects ([`project::probe`]), re-probed on change
//!   ([`project::reprobe`]).
//!
//! Ticket C-05:
//!
//! - [`jobs`]: the job runner: one queue per build root, Mix-lock awareness, job records,
//!   Expert's priority while user jobs run, and the `compile.redundant` counter (T5).
//!
//! Ticket C-08:
//!
//! - [`warm`]: opt-in warm-on-open: `deps.get` when needed and a background compile at
//!   reduced priority through the job queue, for trusted projects only.
//!
//! Ticket C-07:
//!
//! - [`format`]: `mix format` on an unsaved buffer (stdin, the file's path for the right
//!   `.formatter.exs`), the fallback when Expert cannot format; trusted only.
//!
//! Ticket C-10:
//!
//! - [`reload`]: the fast iteration loop: how a running session loads saved code (IEx
//!   `recompile`, Phoenix's code reloader, nothing), its state for the UI, the console
//!   output it reads and the IEx prompt check; nothing here restarts a VM.
//!
//! Ticket C-16:
//!
//! - [`new_project`]: the New Project wizard's core: templates and options, the exact
//!   generator command lines, name checks, Mix archives, the predicted file tree, and
//!   generating into a staging folder with Cancel.
//!
//! Decisions: ADR 0050 (window, Expert pin, Mix lock and JSON findings), ADR 0051
//! (resolution order, version managers, shims, login shell), ADR 0370 ([`launch_env`]: what
//! a Finder launch lacks), ADRs 0130-0135 (trust store,
//! enforcement, provisional model, probe, re-probe, GUI integration). The GUI contract is
//! in `crates/ide-mix/README.md`.

pub mod child_env;
pub mod decl;
pub mod deps_build;
pub mod doctor;
pub mod env;
pub mod explain;
pub mod format;
pub mod generators;
pub mod inspect;
pub mod jobs;
pub mod launch_env;
pub mod lint;
pub mod manager;
pub mod new_project;
pub mod phoenix;
pub mod probe;
pub mod project;
pub mod reload;
mod run;
pub mod run_config;
pub mod search;
pub mod toolchain;
pub mod trust;
pub mod version;
pub mod warm;
pub mod window;

#[cfg(test)]
mod testutil;

pub use doctor::{Problem, ProblemKind, Severity, ToolKind};
pub use env::HostEnv;
pub use project::{App, Dep, DepOptions, FileModeReason, Origin, ProbeError, ProjectModel};
pub use toolchain::{
    ExplicitPaths, LoginShell, Method, MethodConfig, Request, Tool, Toolchain, Trust, Versions,
    resolve,
};
pub use trust::{Revocation, TrustError, TrustRecord, TrustStore, TrustedProject};
pub use version::{ElixirVersion, OtpVersion};
pub use window::{Cell, EXPERT, WINDOW, WindowStatus};

/// Compiles the README examples as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
