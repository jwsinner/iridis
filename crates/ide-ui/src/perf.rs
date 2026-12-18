//! Time-to-work markers (ticket A-13; ADRs 0041, 0110): a thin layer over `ide-perf`.
//!
//! The app always records its phase markers in `ide-perf`'s ring (feature `trace` is always
//! on; a marker costs a clock read and a few atomic operations, and startup marks about
//! twenty). With `IRIDIS_TRACE=<file>` the trace is also written to a file, and with
//! `IRIDIS_TRACE_EXIT_AFTER=<phase>[,<phase>…]` the app quits once all those phases were
//! reached: that is how `cargo xtask perf-e2e` drives it. The About/Performance dialog reads
//! the same markers ([`ide_perf::trace::first_marks`]).

use std::sync::OnceLock;
use std::time::Instant;

pub use ide_perf::Phase;
use ide_perf::trace;

static START: OnceLock<Instant> = OnceLock::new();

/// Starts recording (to a file if the environment asks for it, else in memory) and marks
/// [`Phase::ProcessStart`]. Call first thing in `main`.
pub fn start() {
    START.get_or_init(Instant::now);
    ide_perf::init();
    trace::ensure_recording();
}

/// Marks `phase` now. Returns `true` if a perf run asked the app to stop here (the trace is
/// then written); the caller quits (see [`reached`]).
pub fn mark(phase: Phase) -> bool {
    ide_perf::mark(phase);
    ide_perf::finish_if(phase)
}

/// Marks `phase` and quits the app if a perf run asked to stop once it was reached.
pub fn reached(phase: Phase, cx: &mut gpui_kit::App) {
    if mark(phase) {
        log::info!(
            "perf: {} reached; quitting (IRIDIS_TRACE_EXIT_AFTER)",
            phase.name()
        );
        cx.quit();
    }
}

/// Quits the app if a perf run is waiting for `phase` and it was already marked (by another
/// crate, e.g. `ide-lsp` marks [`Phase::ExpertReady`] on its own thread).
pub fn check_exit(phase: Phase, cx: &mut gpui_kit::App) {
    if ide_perf::finish_if(phase) {
        log::info!(
            "perf: {} reached; quitting (IRIDIS_TRACE_EXIT_AFTER)",
            phase.name()
        );
        cx.quit();
    }
}

/// The startup phases shown in the About/Performance dialog, with their labels.
pub const SHOWN: [(Phase, &str); 12] = [
    (Phase::AppInit, "UI framework ready"),
    (Phase::WindowOpened, "window opened"),
    (Phase::FirstFrame, "first frame (launch.cold)"),
    (Phase::SessionRead, "session read"),
    (Phase::ProjectWalked, "project walked"),
    (Phase::WorkspaceRestored, "workspace restored"),
    (Phase::FileVisible, "last file visible (ttw.s1)"),
    (Phase::SyntacticIndexReady, "outline + symbols (ttw.s2)"),
    (Phase::ToolchainResolveEnd, "toolchain resolved"),
    (Phase::ExpertReady, "Expert answers (ttw.s3)"),
    (Phase::FormatterPrepareEnd, "ExUnit formatter ready"),
    (Phase::FirstRunnable, "first test runnable (ttw.s4)"),
];

/// Milliseconds after `main()` at which each phase of [`SHOWN`] was first reached.
pub fn shown_marks() -> impl Iterator<Item = (&'static str, Option<f64>)> {
    let marks = trace::first_marks();
    SHOWN
        .iter()
        .map(move |&(p, label)| (label, marks[p.id() as usize].map(|ns| ns as f64 / 1e6)))
}

/// Milliseconds from the harness's launch to `main()`, when a perf run passed its launch time.
pub fn launch_to_main_ms() -> Option<f64> {
    trace::launch_to_start_ns().map(|ns| ns as f64 / 1e6)
}

/// Milliseconds since [`start`] (0 before it), for log lines.
pub fn get_elapsed_ms() -> f64 {
    START
        .get()
        .map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0)
}
