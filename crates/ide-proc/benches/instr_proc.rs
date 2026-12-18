//! Instruction counts for spawning and stopping owned trees (Callgrind via gungraun; run
//! with `cargo xtask bench instr --package ide-proc`). Linux only (Callgrind; the bodies spawn `/bin/sh`).
//!
//! Callgrind counts user-space instructions of this process only: kernel work (fork/exec,
//! `/proc` reads) and the children are not counted, so these numbers track the code
//! ide-proc adds around the syscalls. The `stop_*` and `live_*` bodies scan the process
//! table, so their counts grow with the number of processes visible (stable inside the
//! benchmark container, which has its own PID namespace). Wall-clock costs, children
//! included: `benches/wall_proc.rs`. Measurements: `docs/perf/a-07-setsid.md`.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[cfg(target_os = "linux")]
include!("linux/instr_proc.rs");

/// The benchmark runs on Linux only.
#[cfg(not(target_os = "linux"))]
fn main() {}
