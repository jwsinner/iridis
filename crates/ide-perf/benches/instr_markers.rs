//! Instruction-count benchmarks (Callgrind via gungraun; run with `cargo xtask bench instr`).
//!
//! - `mark_disabled` vs `empty`: with the `trace` feature off, 1000 `mark()` calls must cost
//!   exactly the same instructions as the loop without them. `cargo xtask bench instr`
//!   enforces the equality (`[[zero_cost]]` in perf/bench.toml): ticket A-02's "`mark()`
//!   compiles to nothing with tracing disabled".
//! - `sample_checksum`: the harness self-test sample. Built with the `selftest-slow` feature it
//!   does extra work, which `cargo xtask bench instr --selftest` uses to prove the gate fails.

// gungraun's macros generate undocumented public items and call `format!` (bench harness
// code, never on a hot path).
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_perf::Phase;

#[library_benchmark]
fn empty() -> u32 {
    let mut acc = 0u32;
    for i in 0..1000u32 {
        acc = acc.wrapping_add(black_box(i));
    }
    acc
}

#[library_benchmark]
fn mark_disabled() -> u32 {
    let mut acc = 0u32;
    for i in 0..1000u32 {
        acc = acc.wrapping_add(black_box(i));
        ide_perf::mark(Phase::FileVisible);
    }
    acc
}

/// FNV-1a over `data`; with `selftest-slow`, a second, redundant pass (about 2x the
/// instructions), standing in for an accidental regression.
fn sample_checksum(data: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in data {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    #[cfg(feature = "selftest-slow")]
    for &b in data {
        h = black_box((h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    }
    h
}

fn sample_input() -> Vec<u8> {
    (0..16 * 1024u32).map(|i| (i * 31 % 251) as u8).collect()
}

#[library_benchmark]
#[bench::kib16(setup = sample_input)]
fn sample(data: Vec<u8>) -> u64 {
    black_box(sample_checksum(black_box(&data)))
}

library_benchmark_group!(name = markers, benchmarks = [empty, mark_disabled]);
library_benchmark_group!(name = selftest, benchmarks = [sample]);
main!(library_benchmark_groups = markers, selftest);
