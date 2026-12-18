//! Phase markers, trace export and the counting allocator for test builds.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework, and no
//! dependencies at all, so any crate (including the GUI's first-frame callback) can call
//! [`mark`] without pulling anything in.
//!
//! # Phase markers
//!
//! ```
//! use ide_perf::Phase;
//!
//! fn main() {
//!     ide_perf::init(); // first thing in main: reads IRIDIS_TRACE, records Phase::ProcessStart
//!     // ... build the window ...
//!     ide_perf::mark(Phase::FirstFrame); // e.g. from the first-frame callback
//!     // ... restore the workspace, open the last file ...
//!     ide_perf::mark(Phase::FileVisible);
//!     if ide_perf::finish_if(Phase::FileVisible) {
//!         return; // a perf-e2e run asked to stop here; the trace is written
//!     }
//! }
//! ```
//!
//! Without the `trace` cargo feature, [`init`], [`mark`] and [`finish_if`] are empty
//! `#[inline(always)]` functions: calls compile to nothing (checked by instruction count,
//! `benches/instr_markers.rs`). With the feature, a marker costs one relaxed atomic load when
//! tracing is off at runtime, and a clock read plus four atomic operations when it is on (see
//! [`trace`] for the ring buffer and the file format).
//!
//! # Allocation assertions (feature `counting-alloc`, test builds only)
//!
//! See [`alloc`] (rendered only with the feature) and `perf/README.md`.

pub mod phase;
pub mod trace;

#[cfg(feature = "counting-alloc")]
pub mod alloc;

pub use phase::{Phase, PhaseSet};

/// Starts tracing if the environment asks for it, and records [`Phase::ProcessStart`].
///
/// Call it first thing in `main`. Tracing is on when `IRIDIS_TRACE` names an output file
/// (see [`trace::TraceConfig::from_env`]). Calling it again has no effect. Compiles to
/// nothing without the `trace` feature.
#[inline(always)]
pub fn init() {
    #[cfg(feature = "trace")]
    trace::init_from_env();
}

/// Records that `phase` was reached, on the calling thread, now.
///
/// Lock-free and allocation-free; safe to call from any thread, including a UI frame
/// callback. A no-op unless tracing was started ([`init`] or [`trace::start`]). Compiles to
/// nothing without the `trace` feature.
#[inline(always)]
pub fn mark(phase: Phase) {
    #[cfg(feature = "trace")]
    trace::record(phase);
    #[cfg(not(feature = "trace"))]
    let _ = phase;
}

/// Records that `phase` was reached at `at` (taken earlier, perhaps on another thread), from
/// the calling thread now. See [`trace::record_at`]. Compiles to nothing without the `trace`
/// feature.
#[inline(always)]
pub fn mark_at(phase: Phase, at: std::time::Instant) {
    #[cfg(feature = "trace")]
    trace::record_at(phase, at);
    #[cfg(not(feature = "trace"))]
    let _ = (phase, at);
}

/// Writes the trace and returns `true` if `phase` is one of the run's exit phases
/// (`IRIDIS_TRACE_EXIT_AFTER`, a comma list) and **all** of them have now been reached; the
/// caller then exits. Otherwise returns `false`. The trace is written at most once.
///
/// This lets `cargo xtask perf-e2e` drive a GUI: the app marks phases as usual and quits
/// once the scenario's last wanted phase is reached, in whatever order they arrive. Always `false` without the `trace` feature.
#[inline(always)]
pub fn finish_if(phase: Phase) -> bool {
    #[cfg(feature = "trace")]
    {
        trace::finish_if(phase)
    }
    #[cfg(not(feature = "trace"))]
    {
        let _ = phase;
        false
    }
}
