//! Toolchain resolution, trust store, project probe, job queue and build coordination.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.
//!
//! First slice (A-04 demo): [`toolchain::probe_elixir`], which finds `elixir` on `PATH` and
//! reads its version. Full toolchain resolution (version managers, `.tool-versions`, per-project
//! windows) is A-08.

pub mod toolchain;
