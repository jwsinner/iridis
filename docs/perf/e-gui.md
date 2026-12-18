# Phase E GUI (Run / IEx, CONSOLE, RUNTIME view): performance

Measured 2026-12-18 on the shared Linux machine: 16 cores, load average 18–30 from other
lanes. Release builds, run image `iridis-linux-run:spike` under Xvfb. **main** is cf17e4a
and **new** is `ticket/e-gui`. Elixir 1.20.5 / OTP 29.2. Decisions: ADRs 0340–0346.

## Startup: no regression (interleaved rounds, `--runs 5` each, p50 ms)

`cargo xtask perf-e2e --exe … --scenario launch-empty,ttw-library-cold`, alternating
main / new.

| Renderer | Metric | main r1 | main r2 | main r3 | new r1 | new r2 | new r3 | median main → new |
|---|---|---:|---:|---:|---:|---:|---:|---|
| llvmpipe | `launch.cold` (budget 500) | 76.2 | 80.1 | 78.3 | 79.0 | 79.5 | 78.7 | 78.3 → 79.0 |
| llvmpipe | `ttw.s1.cold` | 89.1 | 92.4 | 88.8 | 87.4 | 87.6 | 92.5 | 89.1 → 87.6 |
| llvmpipe | `ttw.s2.cold` | 81.6 | 85.4 | 82.0 | 80.2 | 80.6 | 85.3 | 82.0 → 80.6 |
| Intel, warm cache | `launch.cold` | 44.7 | 43.5 | – | 40.0 | 40.3 | – | 44.1 → 40.2 |
| Intel, warm cache | `ttw.s1.cold` | 51.2 | 49.3 | – | 46.8 | 53.2 | – | 50.3 → 50.0 |
| Intel, warm cache | `ttw.s2.cold` | 41.2 | 42.2 | – | 40.0 | 42.8 | – | 41.7 → 41.4 |

`compile.redundant` was 0 in every round. Nothing of the runtime workspace runs at
startup: the service entity is created empty, and the helper is installed on the first
Run. The differences are within this machine's noise.

## Editor: no regression (`IRIDIS_PERF_EDIT`, 3 interleaved rounds, p95 ms)

| Binary | 10k `edit.input` work | 10k handled | 50k work | 50k handled |
|---|---:|---:|---:|---:|
| main (median of 6.10, 6.19, 4.35 / …) | 6.10 | 2.01 | 10.64 | 6.01 |
| new (median of 6.30, 6.04, 6.30 / …) | 6.30 | 2.12 | 10.67 | 6.04 |

No editor code on the keystroke path changed. `open_read_only` and `dirty_paths` are only
called on runtime navigation.

## Runtime refresh from the GUI (`runtime-otp-lab-10k`, ADR 0346; 10 runs + 1 warm-up)

`fixtures/otp` with `OTP_LAB_WORKERS=10000` (about 10,100 processes). The scenario file
is perf/e2e.toml plus the proposed scenario, run with
`cargo xtask perf-e2e --scenarios-file …`.

| Renderer | `runtime.refresh.full` p50 / p95 (budget 25) | `runtime.refresh.incremental` p50 / p95 (budget 10) | `.full.drawn` p50 | `.incremental.drawn` p50 |
|---|---:|---:|---:|---:|
| llvmpipe | 14.8 / 26.5 | 4.9 / 24.1 | 100.8 | 67.8 |
| Intel UHD | 13.2 / 20.7 | 5.8 / 8.5 | 96.4 | 67.9 |

Where the time goes (one run's app log, Intel; the worker times include the model clone):

| Part | full | incremental |
|---|---:|---:|
| tree: `refresh_tree` (11 CHILDREN answers, 536 rows; 1–8 supervisors unchanged when incremental) | 7.6 ms | 1.6–7.6 ms |
| process table: `refresh_processes` (2,000 rows; delta when incremental) | 13.4 ms | 4.3 ms |
| both applied on the UI thread (the metric) | 13.4 ms | 4.4 ms |
| first frame with the new models starts | +0.6 ms | +15 ms (one frame in flight) |
| next frame request (`.drawn`) | +48 ms | +48 ms |

- **Grouping the parts' redraws** (ADR 0340) made the biggest difference. Before, the
  tree's swap notified the view at once. The frame that started then held the UI thread
  while the process table's answer waited to be applied: `incremental` was 12.1 / 21.5
  ms with the table's worker done at 9.8 ms. Now the view is notified once, when both
  parts are in.
- **`.drawn` is mostly Xvfb.** The frame that draws the change starts within a frame
  interval of the swap on both renderers. The next request comes ~48 ms later on both,
  so presentation through Xvfb's software path (no DRI3; ADR 0331) takes that time, not
  the view. That is why `.drawn` is informational and has no budget.
- The p95 overshoots on llvmpipe come from runs where the machine's load average was
  above 20. Both renderers' p50s are at about half the budgets.

## Other costs

- **UI thread while a run is idle:** one tick every 250 ms: `poll()`, `status()` and a
  node-table fingerprint. Uptime redraws the header once a second. Nothing is sampled from
  the VM.
- **Process table:** loaded on first open of PROCESSES and on Refresh only (spec §8.8.2).
  Search runs over the table's interned strings into a reused index vector, per keystroke.
- **Inspector:** OtpLab.Big (600 KB process, depth 8, 100 per collection) took 0.5 ms in
  `sys:get_state` and 25.6 ms to the ready view (debug build), decoded and laid out on a
  worker. OtpLab.Vault took 4.1 ms.
- **IEx terminal:** the UI copies the visible screen (≤ rows × cols cells) under the lock
  per frame. It wakes only when output arrives (bounded(1) channel).
- **Binary:** stripped release +1.26 MB (65.04 → 66.30 MB): the runtime UI and vt100/vte.

## Reproduce

```sh
# Startup (alternate binaries; software default, add --gpu intel --shader-cache warm with
# --device /dev/dri and the render/video groups):
cargo xtask perf-e2e --exe target/release/iridis --scenario launch-empty,ttw-library-cold --runs 5
# Runtime refresh (needs elixir on PATH; scenario text in ADR 0346):
cat perf/e2e.toml runtime-scenario.toml > /tmp/e2e.toml
cargo xtask perf-e2e --exe target/release/iridis --scenarios-file /tmp/e2e.toml \
  --scenario runtime-otp-lab-10k --runs 10
# Editor:
IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_LINES=10000,50000 target/release/iridis fixtures/library
```
