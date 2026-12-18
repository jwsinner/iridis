//! Startup phase markers (A-04 item 1, A-13 groundwork).
//!
//! Times are measured from `main()` entry (the earliest point Rust code runs; OS loader time
//! before it is not included). Each phase is recorded once, lock-free, and logged. `ide-perf`
//! (A-02) will own the general marker API and trace export; this is the demo's minimal subset.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

/// A startup phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The platform window exists and its root view is being built.
    WindowOpened,
    /// The first frame was drawn.
    FirstFrame,
    /// The project's file tree was drawn (walk finished and rendered).
    ProjectVisible,
    /// The outline (Application view) for the project was built.
    OutlineReady,
    /// The first file opened in an editor was drawn.
    FirstFileVisible,
}

const PHASES: [Phase; 5] = [
    Phase::WindowOpened,
    Phase::FirstFrame,
    Phase::ProjectVisible,
    Phase::OutlineReady,
    Phase::FirstFileVisible,
];

impl Phase {
    fn index(self) -> usize {
        self as usize
    }

    /// Human-readable label.
    pub fn label(self) -> &'static str {
        match self {
            Phase::WindowOpened => "window opened",
            Phase::FirstFrame => "first frame",
            Phase::ProjectVisible => "project visible",
            Phase::OutlineReady => "outline ready",
            Phase::FirstFileVisible => "first file visible",
        }
    }
}

/// Microseconds since start, +1 so that 0 means "not reached".
static MARKS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Record the process start. Call first thing in `main`.
pub fn start() {
    START.get_or_init(Instant::now);
}

/// Record `phase` if it hasn't been recorded yet, and log it.
pub fn mark(phase: Phase) {
    let Some(start) = START.get() else { return };
    let us = start.elapsed().as_micros() as u64 + 1;
    if MARKS[phase.index()]
        .compare_exchange(0, us, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        log::info!(
            "perf: {} at {:.1} ms after main()",
            phase.label(),
            (us - 1) as f64 / 1000.0
        );
    }
}

/// Milliseconds after start at which `phase` was reached, if it was.
pub fn get(phase: Phase) -> Option<f64> {
    match MARKS[phase.index()].load(Ordering::Relaxed) {
        0 => None,
        us => Some((us - 1) as f64 / 1000.0),
    }
}

/// All phases with their times.
pub fn all() -> impl Iterator<Item = (Phase, Option<f64>)> {
    PHASES.iter().map(|&p| (p, get(p)))
}

/// Milliseconds since [`start`] (0 before it).
pub fn get_elapsed_ms() -> f64 {
    START
        .get()
        .map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0)
}
