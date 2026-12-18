//! Instruction cost of `mark()` with the `trace` feature on: tracing off at runtime (one
//! atomic load) and on (clock read plus ring-buffer write). Informational; see perf/README.md.

// gungraun's macros generate undocumented public items and call `format!` (bench harness
// code, never on a hot path).
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_perf::Phase;
use ide_perf::trace::{self, TraceConfig};

fn tracing_on() {
    trace::start(TraceConfig {
        output: Some(std::env::temp_dir().join("ide-perf-bench-trace.json")),
        launch_unix_ns: None,
        exit_after: ide_perf::PhaseSet::EMPTY,
        process_name: "bench".into(),
    });
}

#[library_benchmark]
fn runtime_off_x1000() -> u32 {
    let mut acc = 0u32;
    for i in 0..1000u32 {
        acc = acc.wrapping_add(black_box(i));
        ide_perf::mark(Phase::FileVisible);
    }
    acc
}

#[library_benchmark]
#[bench::x1000(setup = tracing_on)]
fn runtime_on_x1000(_: ()) -> u32 {
    let mut acc = 0u32;
    for i in 0..1000u32 {
        acc = acc.wrapping_add(black_box(i));
        ide_perf::mark(Phase::FileVisible);
    }
    acc
}

library_benchmark_group!(
    name = enabled,
    benchmarks = [runtime_off_x1000, runtime_on_x1000]
);
main!(library_benchmark_groups = enabled);
