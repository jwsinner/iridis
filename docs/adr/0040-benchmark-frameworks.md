# 0040 — Benchmark frameworks and the statistics behind the gates

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-02

## Context
tickets.md §3.5 requires two benchmark gates: Callgrind instruction counts, base vs head,
failing on a > 1% regression (Tier 0 locally, Tier 1 on PRs); and statistical wall-clock
micro-benchmarks, base vs head on the same machine, failing on a statistically significant
regression > 5% (Tier 1, self-hosted runner only). A crate must be able to add a benchmark
in a few lines. Valgrind is Linux-only in practice; this machine has none (no sudo), but has
Docker; GitHub's ubuntu-24.04 runners can `apt-get install valgrind`.

## Research
- **gungraun 0.20.1** (renamed iai-callgrind; MIT/Apache-2.0): `#[library_benchmark]` +
  `main!`; runs each benchmark once under Callgrind; setup excluded from the count; writes a
  JSON summary per benchmark (`--save-summary`, schema 7); `--tool-runner=docker` runs only
  Valgrind in a container while the runner stays on the host. Tried here: identical counts
  across repeated runs (5,005 Ir for both the empty loop and the 1000-`mark()` loop; 55,520
  for the sample), ~2 s for three benchmarks via Docker. The library compiles for Windows and
  macOS (benchmarks just don't run there). Needs `gungraun-runner` of the same version.
- **iai** (original): unmaintained since 2021, no setup exclusion.
- **`perf stat -e instructions:u`**: works here (`perf_event_paranoid=1`) but hardware
  counters are usually unavailable or noisy in hosted-runner VMs, and counts include
  interrupt and page-fault noise; not deterministic enough for a 1% gate.
- **criterion 0.8.2** (MIT/Apache-2.0): bootstrap statistics, `--save-baseline` /
  `--baseline-lenient`, writes `change/estimates.json` with point estimates and confidence
  intervals of the relative change of mean and median. With default features off
  (`cargo_bench_support` only) it drops plotters and rayon. Self-test here: a 2.2× slower
  sample is reported +125% with the interval far from zero.
- **divan 0.1.21**: fast to compile, nice API, has allocation profiling, but no saved
  baselines or base-vs-head comparison; we would write the statistics ourselves.
- **tango-bench**: paired (interleaved) base/head sampling, the most drift-resistant method,
  but needs both versions built as dynamic libraries in one process; much more harness
  machinery per crate, smaller community.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. gungraun (instr) + criterion (wall) | Deterministic counts gate 1% reliably; criterion's bootstrap CI is a sound significance test | Standard `cargo bench` targets; two familiar crates; Docker fallback makes instr runnable on any Linux box | — | Two frameworks; sequential base/head wall runs are exposed to drift (mitigated by reserved, fixed-frequency cores) |
| B. gungraun + divan | Same counts; wall stats hand-written | Nicer wall API, faster compile | — | We own the statistics code |
| C. gungraun + tango-bench | Best wall-clock sensitivity (paired) | Dylib build per crate, unusual setup | — | Maturity |
| D. `perf stat` counters only | Real hardware, but noisy in VMs | No Valgrind needed | — | Can't gate 1% on hosted CI |

## Decision
Option A. Convention: `benches/instr_*.rs` are gungraun benchmarks, `benches/wall_*.rs` are
criterion benchmarks; `cargo xtask bench instr|wall` discovers them with `cargo metadata`.
Thresholds live in `perf/bench.toml`.

- **Instruction gate:** compare Callgrind `Ir` per benchmark; fail when
  `(head − base) / base > 1%`. The harness compares the summaries itself rather than using
  gungraun's `--callgrind-limits`, so waivers (`perf/waivers.toml`), zero-cost pairs and one
  Markdown report work the same way for every benchmark.
- **Wall-clock gate:** criterion runs base with `--save-baseline base`, then head with
  `--baseline-lenient base`. A benchmark fails when the **median** change is above +5% **and**
  the lower bound of its 95% bootstrap confidence interval is above zero. Median rather than
  mean: robust to the occasional preempted sample. "Significant and above 5%" rather than
  "confidently above 5%" (lower bound > 5%): the stricter reading would miss real 6–8%
  regressions, and performance is the first priority; the reserved-core runner keeps false
  positives rare.

## Reasoning
Performance: the instruction gate must be deterministic to hold a 1% line, and only Callgrind
is (on any machine, hosted or not). For wall clock, criterion's resampled confidence interval
is a proper significance test with no code of ours to get wrong. Developer experience: both
are plain `cargo bench` targets with widely documented APIs; adding one is a dev-dependency,
a `[[bench]]` entry and a short file (perf/README.md). tango's paired sampling would be more
sensitive, but its per-crate dylib setup costs every contributor; it stays an option if
sequential runs prove too noisy on the runner.

## Consequences
- Bench files in hot crates need `#![allow(clippy::disallowed_macros)]` (gungraun's macros
  call `format!`) and `#![allow(missing_docs)]`; the README template includes both.
- criterion's `alloca` dependency needs a C compiler on the host (MSVC on Windows, clang on
  macOS), only for test/bench builds.
- `gungraun-runner` must match the locked `gungraun` version; the harness installs it into
  `target/tools/` when needed. Upgrading gungraun is one `Cargo.toml` change.

## How to overrule
Switch the wall framework by replacing `benches/wall_*.rs` and `collect_wall` in
`xtask/src/perf/bench.rs`; the instruction gate is independent. Thresholds are in
`perf/bench.toml`.
