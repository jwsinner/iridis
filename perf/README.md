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

The app enables markers with its own dependency feature `ide-perf/trace`. Without it every
call compiles to nothing (checked by instruction count in `bench instr`). With it, a marker
costs 3 instructions while not recording and about 110 while recording
(`instr_markers_enabled`). `ide-ui` always compiles them in and always records in memory
(~20 marks per launch, about 1 µs; ADR 0110): the About → Performance dialog reads them, and
a trace file is written only with `IRIDIS_TRACE`. Phases, their trace names and the metric
each one ends: `crates/ide-perf/src/phase.rs`. Trace format (Chrome trace JSON, opens in
<https://ui.perfetto.dev>; toolchain spans as `"ph":"X"` events): `crates/ide-perf/src/trace.rs`.

Try it:

```sh
IRIDIS_TRACE=target/trace.json cargo run -p ide-perf --example trace_demo --features trace
```

To see what the UI thread was doing during a span, run the app with `IRIDIS_PERF_DIAG=1`
and GPUI's `GPUI_MEASUREMENTS=1` (ADR 0391). It prints timestamped lines to stderr for
every frame (`render`, `painted`, `frame duration`), for each runtime refresh part (queued,
ran, done on the worker with the VM's answer and decode times, UI got it, applied), and
for git status hand-offs. In a perf-e2e scenario, put both in the scenario's `env`.
`docs/perf/p-07-refresh-tail.md` shows how to read them.

## End-to-end runs (`just perf-e2e`)

```sh
just perf-e2e                                          # all scenarios in perf/e2e.toml
cargo xtask perf-e2e --scenario ttw-library-cold,ttw-library-warm --runs 5 --no-write
cargo xtask perf-e2e --exe path/to/iridis --scenario ttw-floor   # measure a prebuilt binary
cargo xtask perf-e2e --scenarios-file my-trial.toml --no-write # a proposed scenario, before the lead applies it
```

Each scenario is built in release (or taken from `--exe`), run `warmup + runs` times with
`IRIDIS_TRACE`, `IRIDIS_TRACE_LAUNCH_UNIX_NS` (the spawn time, the trace's zero) and
`IRIDIS_TRACE_EXIT_AFTER` (the app quits once all listed phases were reached); each metric
is the time between two trace events. Results are checked against `budgets.toml` for the
current OS and written to `perf/results/<os>/<UTC date>-<commit>.json` (schema in
`xtask/src/perf/results.rs`). Set `IRIDIS_PERF_MACHINE` to the machine's label from
`machines.md`.

**Scenarios** (stage definitions: ADR 0110, `docs/perf/a-13-ttw.md`):

| Scenario | What | Metrics |
|---|---|---|
| `trace-demo` | `ide-perf`'s stand-in app; no display needed (harness self-test) | `harness.trace_demo.*` |
| `ttw-floor` | `iridis --perf-floor`: exec + GPUI init + one window with one line of text + its first frame, no IDE work (ADR 0332); the `ttw.s1` floor | `floor.ttw_s1`, `floor.exec`, `floor.ui` (`floor.highlight` until ADR 0332's TOML is applied: 0 since P-05) |
| `launch-empty` | the IDE on an empty folder, fresh app data | `launch.cold` (budget 500 ms) |
| `ttw-library-cold` | first-ever open of `fixtures/library` with `lib/sample_bank/account.ex` | `ttw.s1`–`s4.cold`, `launch.first_frame.cold` |
| `ttw-library-warm` | reopen (session restore) of the same project | `ttw.s1`–`s4.warm`, `launch.first_frame.warm` |

- **Cold** = a fresh app-data directory per run (`IRIDIS_DATA_DIR`) and the project copy's
  `_build/` and `.expert/` deleted (`deps/` stay: fixtures are "with dependencies fetched").
  **Warm** = one data directory; the warm-up run opens the file and writes the session,
  the saved project tree and the index caches (ADRs 0350, 0351). The first run of a warm
  scenario starts 2.1 s after its project copy, so the tree's directory stamps are not racy
  (ADR 0353). The page cache is not dropped. The app's caches follow `IRIDIS_DATA_DIR`
  (`<data>/cache/{tree,index,git}`), so a cold run never sees another run's.
- **Projects**: `project = "fixtures/…"` copies a repository directory (without `deps/`);
  `fixture_project = "phoenix-with-deps"` uses a fetched fixture (`cargo xtask fixtures
  fetch`, `IRIDIS_FIXTURES_DIR`) with its `deps/`, hard-linked where the file system allows,
  else copied with the files' modification times; the scenario is skipped with a note when
  the fixture is not fetched. Hard links share the fixture cache's files, so editing
  scenarios (`IRIDIS_PERF_S2F`) are refused with it (ADR 0353).
- **Split** (ADR 0111): `ttw.*` metrics are also written as `<metric>.ide` and
  `<metric>.toolchain` (time inside `toolchain.*` spans of the trace); `ttw.s1` gets `floor`
  and `x_floor` from `ttw-floor` when both run.
- **Toolchain stages** (`ttw.s3` Expert, `ttw.s4` first runnable) run only because the
  scenarios set `IRIDIS_TRUST_FOR_PERF=1`, a **perf-harness-only** switch that treats the
  opened project as trusted (until C-01's trust flow; never set it otherwise). They need
  an Elixir cell first on `PATH`; without one they are skipped with a note. Expert itself is
  taken from Iridis's cache (A-09) or downloaded on first use; `IRIDIS_EXPERT_CACHE=<dir>`
  points at another cache. Use a UTF-8 locale (`LANG=C.UTF-8`): Expert 0.2.6 fails to start
  when `elixir` prints its latin1 warning.
- Fixture copies, per-run app data, traces (`run-N.json`) and the app's logs are under
  `target/perf/e2e/<scenario>/`.

**Linux:** needs a display. With no `DISPLAY`, the harness starts its own `Xvfb -noreset`
(`:90`–`:119`) once per invocation; `--no-xvfb` turns that off. (`-noreset` because a
resetting server makes a run that starts right after the previous one wait 7–8 ms, ADR 0333.)
**Renderer** (ADR 0331): `--gpu software` (default) renders with Mesa's lavapipe, which is
comparable across hosts and is the only renderer budgets are proposed from. `--gpu intel` uses
the Intel iGPU through ANV (in Docker: `--device /dev/dri --group-add <render gid> --group-add
<video gid>`; under the private Xvfb the harness sets `MESA_VK_WSI_DEBUG=sw`). `--gpu system`
leaves the choice to the Vulkan loader. `--shader-cache warm|cold` keeps Mesa's shader cache
across runs (the warm-up fills it), or empties it before every run. The adapter the app drew
with is recorded per scenario (`renderer`) and checked against the request. Label results by
renderer (`IRIDIS_PERF_MACHINE=…-xvfb-llvmpipe` / `…-xvfb-anv`). Agents without the GPUI
libraries build and run in Docker (`iridis-linux-build:spike` / `iridis-linux-run:spike`,
see `docs/research/frontend-gpui-windows.md`), e.g.
`cargo xtask perf-e2e --exe /target/release/iridis` inside the run image.

**macOS / Windows:** run from a logged-in, unlocked session (the window opens for a few
seconds per run; don't click it). PowerShell:

```powershell
$env:IRIDIS_PERF_MACHINE = "founder-windows"
cargo xtask perf-e2e                       # builds ide-ui in release first
cargo xtask perf-e2e --exe .\Iridis-demo-windows-x86_64\iridis.exe --no-write   # the demo zip
```

The demo workflow (`demo.yml`) runs the GUI scenarios once on the hosted Windows runner,
informational, without Elixir (`ttw.s3`/`s4` skipped), and puts the table in the job summary.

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
