//! A stand-in app for `cargo xtask perf-e2e` until the GUI adopts the markers (ticket A-13).
//!
//! It marks the time-to-work phases the way the IDE will, with small sleeps standing in for
//! the real work, and stops when the harness asks (`IRIDIS_TRACE_EXIT_AFTER`):
//!
//! ```text
//! IRIDIS_TRACE=target/trace.json cargo run -p ide-perf --example trace_demo --features trace
//! ```
//!
//! Open the resulting file in <https://ui.perfetto.dev>.

use std::time::Duration;

use ide_perf::Phase;

fn work(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn main() {
    ide_perf::init();
    let steps = [
        (Phase::FirstFrame, 2),
        (Phase::WorkspaceRestored, 1),
        (Phase::FileVisible, 1),
        (Phase::SyntacticIndexReady, 3),
        (Phase::ExpertReady, 2),
        (Phase::FirstRunnable, 1),
        (Phase::SaveIssued, 1),
        (Phase::DiagnosticsShown, 2),
        (Phase::TestResultShown, 2),
        (Phase::AppReflected, 1),
    ];
    for (phase, ms) in steps {
        work(ms);
        ide_perf::mark(phase);
        if ide_perf::finish_if(phase) {
            return;
        }
    }
    // No exit phase requested: write the trace (if tracing) at the end.
    if let Err(e) = ide_perf::trace::finish() {
        eprintln!("trace_demo: {e}");
        std::process::exit(1);
    }
}
