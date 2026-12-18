//! Wall clock for spawning and stopping owned trees, children included (criterion;
//! authoritative only on the reserved-core runner, perf/machines.md). Linux only.
//! Measurements: `docs/perf/a-07-setsid.md`.

#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[cfg(target_os = "linux")]
include!("linux/wall_proc.rs");

/// The benchmark runs on Linux only.
#[cfg(not(target_os = "linux"))]
fn main() {}
