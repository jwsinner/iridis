# Performance harness

The measurement layers of tickets.md §3.5 (ticket A-02). Protected path: changes to budgets,
thresholds and harness configuration are lead-agent decisions (tickets.md §3.6).

| File | What |
|---|---|
| `budgets.toml` | Budgets per metric, fixture, percentile and OS (schema below) |
| `bench.toml` | Gate thresholds: instruction counts, wall clock, ratchet; zero-cost pairs |
| `waivers.toml` | Temporary, expiring exceptions |
| `e2e.toml` | End-to-end scenarios for `perf-e2e` |
| `hot-crates.toml`, `hot-clippy.toml` | Hot-crate code rules (§3.4, ADR 0006) |
| `machines.md` | Reference machines; how to set up the self-hosted runner |
| `results/<os>/` | End-to-end results, one JSON file per run |
| `docker/valgrind.Dockerfile` | Valgrind for hosts without it |

Decisions: ADR 0040 (benchmark frameworks and statistics), 0041 (phase markers, trace
format, counting allocator), 0042 (where each gate runs, base vs head, nightly and ratchet).

## What gates where

| Check | Command | Tier 0 (local) | Tier 1 (PR) | Tier 3 |
|---|---|---|---|---|
| Allocation counts | `cargo test` (`assert_allocs!`) | yes | yes (`linux` job) | — |
| Instruction counts, > 1% fails | `cargo xtask bench instr` | when touching a benchmarked path | `bench-instr` job (hosted now, runner later) | — |
| `mark()` costs 0 without `trace` | part of `bench instr` (`[[instr.zero_cost]]`) | same | same | — |
| Wall clock, significant > 5% fails | `cargo xtask bench wall` | informational only | `bench-wall` job, runner only | — |
| Budgets and waivers are valid, none expired | `cargo xtask perf check-budgets`, `check-waivers` | `just check` | `linux` job | — |
| End-to-end budgets per OS | `just perf-e2e` | informational | — | nightly (Linux runner), weekly by hand (macOS, Windows) |
| Ratchet | `cargo xtask perf ratchet` | dry run | — | nightly, opens a PR |

## Instruction-count benchmarks (gungraun / Callgrind)

Add `crates/<crate>/benches/instr_<name>.rs`; the `instr_` prefix is how the harness finds
it. In the crate's `Cargo.toml`:

```toml
[dev-dependencies]
gungraun = "0.20.1"

[[bench]]
name = "instr_reparse"
harness = false
```

```rust
//! Instruction counts for incremental reparse (budget index.reparse).

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};

fn setup() -> MyInput { /* not measured */ }

#[library_benchmark]
#[bench::small(setup = setup)]
fn reparse(input: MyInput) -> usize {
    black_box(my_crate::reparse(black_box(&input)))
}

library_benchmark_group!(name = reparse_group, benchmarks = [reparse]);
main!(library_benchmark_groups = reparse_group);
```

Only the benchmark function's body is measured; setup isn't. Each benchmark runs once under
Callgrind, so counts are deterministic: the same build gives the same number on any Linux
machine, which is why this gate can run on hosted CI.

Run:

```sh
cargo xtask bench instr                  # head (working tree) vs merge base with main
cargo xtask bench instr --base HEAD~3    # vs another commit
cargo xtask bench instr --no-base        # just print counts
cargo xtask bench instr --package ide-index
cargo xtask bench instr --selftest       # proves the gate fails a slowed sample
```

The base commit is checked out at `target/perf/base-src` (a git worktree), built with the
same target directory, measured once and cached as `target/perf/instr/base-<commit>.json`;
later runs against the same base only measure head (`--rebuild-base` forces it). Valgrind is
used from the host if installed, otherwise from the Docker image `iridis-bench:valgrind`,
built on first use (`IRIDIS_VALGRIND=native|docker` forces one). `gungraun-runner` must
match the `gungraun` version in `Cargo.lock`; the harness installs it into `target/tools/`
if it isn't on `PATH`.

Reading the report: one row per benchmark (`package::bench::group::function.id`), base and
head instruction counts (Callgrind `Ir`), change, verdict (`ok`, `improved`, `REGRESSED`,
`waived (ticket)`, `new`, `removed`). The table is also written to
`target/perf/instr/report.md` (paste it into the PR description) and to the CI job summary.
Callgrind profiles for a closer look are under `target/perf/instr/home-head/…/callgrind.*.out`
(`callgrind_annotate`, KCachegrind).

## Wall-clock benchmarks (criterion)

Add `crates/<crate>/benches/wall_<name>.rs` with `criterion = { version = "0.8.2",
default-features = false, features = ["cargo_bench_support"] }` as a dev-dependency and
`harness = false`; write it as an ordinary criterion benchmark (see
`crates/ide-perf/benches/wall_sample.rs`).

```sh
cargo xtask bench wall            # head vs base; settings from perf/bench.toml [wall]
cargo xtask bench wall --selftest
```

The gate fails when the median got slower by more than 5% **and** criterion's bootstrap 95%
confidence interval for the change lies entirely above zero. On a laptop the numbers are
indicative only; the gate is authoritative on the runner's reserved, fixed-frequency cores
(`perf/machines.md`), where `IRIDIS_BENCH_CPUS` pins the run with `taskset`.

## Allocation assertions

```toml
[dev-dependencies]
ide-perf = { path = "../ide-perf", features = ["counting-alloc"] }
```

```rust
// tests/allocs.rs — an integration test is its own binary; install the allocator there.
#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

#[test]
fn keystroke_allocates_nothing() {
    let mut doc = warm_document();          // grow buffers first
    ide_perf::assert_allocs!(0, || doc.insert_char('x'));
    let n = ide_perf::assert_allocs!(<= 2, || doc.snapshot()).len(); // upper bound
}
```

Counts are per thread and only inside the closure, so parallel tests don't interfere. An
exact count also fails when the count drops ("lower the expectation"), so improvements are
locked in. If the allocator isn't installed the assertion panics rather than passing.

## Phase markers and traces

```rust
fn main() {
    ide_perf::init();                         // reads IRIDIS_TRACE; marks process.start
    // ... in the first-frame callback:
    ide_perf::mark(ide_perf::Phase::FirstFrame);
    // ... once the last file is visible and editable:
    ide_perf::mark(ide_perf::Phase::FileVisible);
    if ide_perf::finish_if(ide_perf::Phase::FileVisible) { /* quit: perf-e2e run */ }
}
```

The app enables markers with its own feature forwarding to `ide-perf/trace` (e.g. `ide-ui`
feature `trace = ["ide-perf/trace"]`). Without it every call compiles to nothing (checked by
instruction count in `bench instr`). With it, a marker costs 3 instructions while tracing is
off at runtime and about 110 while on (`instr_markers_enabled`). Phases, their trace names
and the metric each one ends: `crates/ide-perf/src/phase.rs`. Trace format (Chrome trace
JSON, opens in <https://ui.perfetto.dev>): `crates/ide-perf/src/trace.rs`.

Try it:

```sh
IRIDIS_TRACE=target/trace.json cargo run -p ide-perf --example trace_demo --features trace
```

## End-to-end runs (`just perf-e2e`)

```sh
just perf-e2e                               # all scenarios in perf/e2e.toml
cargo xtask perf-e2e --scenario trace-demo --runs 20 --no-write
```

Each scenario is built in release, run `warmup + runs` times with `IRIDIS_TRACE`,
`IRIDIS_TRACE_LAUNCH_UNIX_NS` (the spawn time, the trace's zero) and
`IRIDIS_TRACE_EXIT_AFTER`; each metric is the time between two trace events. Results are
checked against `budgets.toml` for the current OS and written to
`perf/results/<os>/<UTC date>-<commit>.json` (schema in `xtask/src/perf/results.rs`). Set
`IRIDIS_PERF_MACHINE` to the machine's label from `machines.md`. Until ticket A-13 the only
scenario is the `trace_demo` stand-in app.

## Budgets (`budgets.toml`)

```toml
[[budget]]
metric = "edit.open"        # dotted name (tickets.md §3.2)
fixture = "large-file-10k"
percentile = 95             # optional; absent = the worst sample must meet it
os = "windows"              # optional; absent = all OSes; an OS entry overrides the all-OS one
unit = "ms"                 # ms | frames | MiB | count | x-floor | x-ripgrep
threshold = 16.0            # pass when value <= threshold
floor = 4.0                 # optional speed-of-light floor (same unit)
note = "..."                # optional
```

`cargo xtask perf check-budgets` validates names, units, ranges, floor ≤ threshold and
duplicates.

## Waivers (`waivers.toml`)

A regression that has to land is waived, never hidden: name the benchmark id (or budget
metric, optionally fixture and OS), the tolerated percentage, the ticket that removes it, a
reason, and `created`/`expires` dates at most 30 days apart. `cargo xtask perf
check-waivers` (CI) fails once a waiver has expired.

## Ratchet

`cargo xtask perf ratchet` reads the results, and for every budget beaten by more than 10% in
each of the last 7 runs on an OS, proposes the worst of those runs + 10%, rounded up to three
significant digits, never below the floor (an all-OS budget gets a new OS-specific entry).
It prints a diff; `--write` applies it; `--pr-body FILE` writes the PR description. The
nightly workflow runs it against the `perf-results` branch and opens the PR (ADR 0042).
