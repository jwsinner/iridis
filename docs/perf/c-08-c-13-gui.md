# C-08 / C-13 GUI: warm on open and dependency fetch in the window, performance

Measured 2026-12-18 on the shared Linux machine (i7-11850H, 16 threads). The load average
was 19–25 from other lanes. Elixir 1.20.5 / OTP 29.2, Expert 0.2.6, release builds.

- **main** is 9abb873 and **new** is `ticket/c-08-c-13-gui`.
- GUI runs used `iridis-linux-run:spike` under Xvfb, on Intel (Mesa ANV, warm shader cache)
  and on software (llvmpipe).
- Hex ran offline (`HEX_OFFLINE=1`) against a local mirror in `HEX_HOME`. Nothing here
  contacted hex.pm.
- Decisions are in ADRs 0400–0403.

## `warm.first_run`: the first run after warm-on-open (budget p95 ≤ 1500 ms, ADR 0314)

The `warm-phoenix` scenario was proposed in ADR 0403. It ran from a copy of the scenarios
file: `cargo xtask perf-e2e --exe <release iridis> --scenarios-file <copy> --scenario
warm-phoenix`, with software rendering.

- **Each measured run:** opens `fixtures/phoenix` trusted with `_build` deleted. The warm-up
  compiles `dev`, then the driver (`IRIDIS_PERF_WARM=1`) starts `mix run -e
  IO.puts(:iridis_first_run)` as a user job.
- **Warm-up run:** fetched the deps through the warm-up's `mix deps.get`, from the mirror.

| Scenario | Metric | p50 (ms) | p95 (ms) | runs |
|---|---|---:|---:|---:|
| warm-phoenix | `warm.first_run` (`run.first_run_start` → `run.first_run_done`) | **454.6** | **904.5** | 5 |
| warm-phoenix | launch → `run.first_run_done` (information) | 12 346.6 | 12 821.7 | 5 |
| warm-phoenix-off (`IRIDIS_PERF_WARM=off`, deps pre-seeded) | the same first run, a cold compile | 12 692.8 | 13 888.6 | 3 |

The budget holds (p95 905 ms ≤ 1500 ms). With the warm-up on, the first run takes 0.45 s
instead of 12.7 s: the compile has moved into the time between opening and the first
click. The run's remaining time is the BEAM booting, plus `mix run` loading the compiled
app. The suite counter `compile.redundant` was 0 in all runs.

## The UI thread

- **Warm-up:** while a warm-up runs, a 250 ms ticker locks the report, clones it (one or two
  steps) and lists the job handles it has not seen (not timed separately: a lock, a clone and a
  comparison). Job events
  (`Yielded`, `Finished`) reach the UI through one forwarding thread per window
  (`iridis-ui-jobs`, shared with the fetch). The settings file is read and written on a
  worker. `ide_mix::warm::start` (dependency check by file reads, < 1 ms) also runs on a
  worker.
- **Fetch:** `DepTransaction::begin`, the planner's write, `fetch` (the submit),
  `FetchJob::finish` (lock read, downloads listing), the two text diffs, and Restore /
  refresh all run on workers. The output ticker (200 ms) runs only while the job runs. It
  copies the new output since the last tick, strips ANSI and keeps the last 5 000 lines
  in a virtualized list.
- **Measured:** in the GUI run (debug build, Xvfb), adding `ex_doc` to phoenix with every
  dependency fetched from the mirror took 1.9–2.1 s from the job's start to "Dependencies
  fetched". That is the `mix deps.get` time (`hex: fetch ended: Resolved (exit 0 · 2.1 s)`).

## Startup and editing: no regression

Nothing new runs before the first frame except the following, all on the UI thread at
`Workspace::new`:
- one `on_app_quit` registration;
- one key binding;
- three palette entries;
- `warm_open`, which starts a background settings read.

The fetch panel and the warm state are created only when used.

**Interleaved launches in one container** (Xvfb `-noreset`, base and new alternating,
order flipped each pair, fresh app data each launch; p50 / p95 ms, paired Δ = median of
new − base per pair):

| Renderer | Metric | n | main | new | paired Δ |
|---|---|---:|---:|---:|---:|
| Intel, warm cache | `launch.cold` (empty folder) | 40 | 42.7 / 44.6 | 42.7 / 44.1 | −0.1 |
| | `ttw.s1.cold` (library, `account.ex`) | 30 | 52.7 / 62.8 | 53.5 / 58.7 | −0.7 |
| software | `launch.cold` (empty folder) | 40 | 76.4 / 85.1 | 76.1 / 87.3 | +0.2 |
| | `ttw.s1.cold` (library, `account.ex`) | 30 | 87.7 / 102.8 | 86.9 / 103.8 | −1.2 |

**`cargo xtask perf-e2e` rounds** (`ttw-floor`, `launch-empty`, `ttw-library-cold` as in
`perf/e2e.toml` with fewer runs; base and new back to back, order flipped per round,
`--shader-cache warm`):
- 4 rounds × 3 runs, plus 6 rounds × 10 runs for the floor and `launch.cold`;
- median of the per-invocation p50s;
- paired Δ = median over rounds of new − base.

| Renderer | Metric | rounds | paired Δ (ms) |
|---|---|---:|---:|
| Intel | `floor.ttw_s1` | 10 | +0.8 |
| | `launch.cold` | 10 | +3.5 |
| | `ttw.s1.cold` | 4 | −2.3 |
| | `ttw.s4.cold` | 4 | −26.5 |
| software | `floor.ttw_s1` | 10 | −6.0 |
| | `launch.cold` | 10 | +3.5 |
| | `ttw.s1.cold` | 4 | +2.8 |
| | `ttw.s4.cold` | 4 | +7.6 |

The harness rounds were taken while the load average went from 6 to 25. In those rounds the
floor, which runs no IDE code at all, moved by −16 to +34 ms between paired invocations,
and `launch.cold` by −31 to +76 ms. The +3.5 ms is inside that spread: 7 of 10 rounds were
positive, which is not significant. The direct interleave above, with less overhead per
launch, shows no difference.

**`edit.input`** (`IRIDIS_PERF_EDIT`, 10 000 lines typed into phoenix-with-deps
`accounts/user.ex` while the index builds; 3 runs per binary and renderer, interleaved;
medians of the per-run values):

| Renderer | Binary | work p50 / p95 (ms) | painted p50 / p95 (ms) | painted p95 (frames) | lost |
|---|---|---:|---:|---:|---:|
| software | main | 3.28 / 6.27 | 3.94 / 15.49 | 0.93 | 0 |
| software | new | 2.81 / 6.89 | 5.30 / 12.60 | 0.76 | 0 |
| Intel | main | 3.05 / 6.18 | 10.85 / 18.57 | 1.11 | 0 |
| Intel | new | 2.90 / 5.88 | 8.22 / 17.62 | 1.06 | 0 |

## Reproduce

```sh
# The scenario (ADR 0403 text in a copy of the scenarios file), offline Hex:
HEX_HOME=<cache with the phoenix lock's packages> \
  cargo xtask perf-e2e --exe target/release/iridis --scenarios-file <copy> --scenario warm-phoenix
# Startup comparison: as docs/perf/p-05-startup.md, with --exe for each binary.
# In the app: the log lines "warm-up: started (N step(s))", "warm-up: job-N made way for a
# user job (requeued|promoted)", "warm-up finished: ok in X s", "hex: fetching for … as
# job-N", "hex: fetch ended: Resolved (exit 0 · X s)".
```

A Hex 2.8 registry cache (`$HEX_HOME/cache.bin`) is `"HEX REGISTRY CACHE 1"`, then a
big-endian CRC32 of the rest, then `term_to_binary` of the ETS rows. To merge two caches
into one offline mirror, decode both, keep one row per key and write the result back with
a new CRC. Copy the package tarballs into `packages/hexpm/`.
