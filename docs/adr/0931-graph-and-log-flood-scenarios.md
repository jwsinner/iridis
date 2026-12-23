# 0931 — perf-e2e scenarios for the supervision graph and the log flood

**Status:** accepted (the drivers' samples output and the e2e stop). The two scenarios and
the manifest lines below are proposals for the lead: `perf/e2e.toml` and
`fixtures/manifest.toml` are protected. Lead note (2026-12-23, batch A merge): the proposed `perf/e2e.toml`, `perf/budgets.toml` and `fixtures/manifest.toml` changes were applied as written.
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** hardening A item 2, E-06, O-01 · **Related:** ADRs 0346, 0724, 0730, 0733, 0800, 0801, 0808, 0930, 0936

## Context
Four budgets had a fixture and a threshold but no scenario that measures them:
`runtime.graph.frame` (p95 ≤ 8 ms) and `runtime.graph.layout` (p95 ≤ 4 ms) on
otp-lab-10k (E-06), and `log.flood.frame` (p95 ≤ 8 ms) and `log.flood.latency` (p95 ≤
100 ms) on log-flood-50k (O-01). Both tickets already had an in-app driver that measures
inside the app (`IRIDIS_PERF_GRAPH=measure`, `IRIDIS_PERF_LOG_FLOOD`), but the drivers
printed a summary and kept the window open, so perf-e2e could not run them.

## Decision
- **The drivers write samples** in ADR 0930's format to the file named by
  `IRIDIS_PERF_GRAPH_OUT` and `IRIDIS_PERF_LOG_FLOOD_OUT`: `{"metrics": {...}}` next to
  their existing JSON (the graph's phases, the flood's summary). The graph writes the
  frames of the camera phase with the worst p95 (`runtime.graph.frame`) and the 30
  refreshes' UI-thread work (`runtime.graph.layout`). The flood writes the view's work per
  frame (`log.flood.frame`) and each chunk's append-to-shown latency
  (`log.flood.latency`). Nothing is added to the measured paths: the values were already
  collected for the summaries.
- **Under perf-e2e they stop by themselves** (`perf::e2e_run`): when the samples are
  written the run stops, writes its trace (`perf::write_trace`) and quits. Started by hand,
  they behave as before.
- **The graph driver also measures the links overlay** of the node with the most children
  (ADR 0936), with a process linked to all of WorkerSup's workers. This is in its JSON as
  `links` and in the log, and is **not** part of `runtime.graph.frame`, which stays the
  four camera phases the budget was set on.
- `fixtures/manifest.toml`'s `produced_by` for both fixtures names the scenario.

## Proposals for the lead (protected files, not edited)
**`perf/e2e.toml`**: add these two scenarios (tested with
`cargo xtask perf-e2e --scenarios-file <file> --scenario <name> --no-write`).

```toml
# ---- Supervision graph at 10,000 workers (E-06, ADRs 0724, 0730, 0733, 0931) --------------
# IRIDIS_PERF_GRAPH=measure on fixtures/otp with 10,000 workers under OtpLab.WorkerSup:
# once the project's application runs, the app opens SUPERVISION as a graph with every
# group page open (about 10,018 nodes), drives the camera through four phases of 240
# frames (dots, cards, text, a level-of-detail sweep), then makes 30 refreshes that each
# start or stop 50 workers (and two whole-subtree restarts, informational). It writes the
# frames of the camera phase with the worst p95 (`runtime.graph.frame`: the canvas's
# prepaint + paint + render) and the 30 refreshes' UI-thread work (`runtime.graph.layout`)
# to IRIDIS_PERF_GRAPH_OUT, stops the run, writes its trace and quits. The measured runs'
# samples are pooled. Warm: the warm-up run compiles _build and installs the helper.
# Needs Elixir/OTP on PATH (skipped with a note otherwise).
[[scenario]]
name = "graph-otp-lab-10k"
description = "supervision graph: camera frames and 50-node refreshes at 10,000 workers"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}"]
project = "fixtures/otp"
state = "warm"
env = { IRIDIS_TRUST_FOR_PERF = "1", IRIDIS_PERF_GRAPH = "measure", IRIDIS_PERF_GRAPH_CHILDREN = "10000", OTP_LAB_WORKERS = "10000", HEX_OFFLINE = "1" }
samples_env = "IRIDIS_PERF_GRAPH_OUT"
fixture = "otp-lab-10k"
runs = 5
warmup = 1
timeout_s = 400

[[scenario.metric]]
name = "runtime.graph.frame"
samples = true
requires_toolchain = true

[[scenario.metric]]
name = "runtime.graph.layout"
samples = true
requires_toolchain = true

# ---- Readable output under a 50,000-line flood (O-01, ADRs 0800, 0801, 0808, 0931) --------
# IRIDIS_PERF_LOG_FLOOD: once the window shows the library fixture, the app opens a
# readable view fed as the run console is and appends the committed flood sample, repeated
# to 50,000 lines (the log-flood-50k fixture), at full speed in 4 KiB chunks. When every
# line is shown it writes the view's work per frame (`log.flood.frame`: render + the rows'
# layout) and each chunk's append-to-shown latency (`log.flood.latency`) to
# IRIDIS_PERF_LOG_FLOOD_OUT, writes its trace and quits. Pooled over the measured runs. No
# toolchain needed.
[[scenario]]
name = "log-flood-50k"
description = "readable output: a 50,000-line flood appended at full speed"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}"]
project = "fixtures/library"
state = "cold"
env = { IRIDIS_PERF_LOG_FLOOD = "{root}/crates/ide-output/tests/corpus/elixir-1.20.5/log_flood_sample.log", IRIDIS_PERF_LOG_FLOOD_LINES = "50000" }
samples_env = "IRIDIS_PERF_LOG_FLOOD_OUT"
fixture = "log-flood-50k"
runs = 5
warmup = 1
timeout_s = 120

[[scenario.metric]]
name = "log.flood.frame"
samples = true

[[scenario.metric]]
name = "log.flood.latency"
samples = true
```

**`fixtures/manifest.toml`**: the `produced_by` lines of the two fixtures.

```toml
# [[fixture]] name = "otp-lab-10k"
produced_by = "perf-e2e scenarios runtime-otp-lab-10k (GUI refresh span, ADR 0346) and graph-otp-lab-10k (IRIDIS_PERF_GRAPH=measure, ADR 0931); also ide-runtime gated test phase_e::e02_ten_thousand_processes_limits_and_refresh_cost"

# [[fixture]] name = "log-flood-50k"
produced_by = "perf-e2e scenario log-flood-50k (ADR 0931): IRIDIS_PERF_LOG_FLOOD=crates/ide-output/tests/corpus/elixir-1.20.5/log_flood_sample.log IRIDIS_PERF_LOG_FLOOD_LINES=50000 target/release/iridis fixtures/library (equal to: for i in $(seq 25); do cat <sample>; done | head -n 50000)"
```

`perf/budgets.toml` needs no change: the four budgets exist.

## Measurements
Release builds, the Linux run image (llvmpipe under Xvfb), the scenarios above from a
scratch scenarios file with `--exe`, on a shared host.
- **graph-otp-lab-10k**, 5 runs + 1 warm-up (about 134 s each), load 6.1–11.6:
  `runtime.graph.frame` p50 0.2 / p95 0.7 ms (budget 8); `runtime.graph.layout` p50 1.1 /
  p95 2.5 ms (budget 4). Both ok.
- **log-flood-50k**, 5 runs + 1 warm-up, load 14.5–18.1: `log.flood.frame` p50 0.3 /
  p95 3.8 ms (budget 8); `log.flood.latency` p50 53.4 / p95 90.8 ms (budget 100). Both ok.
  An earlier trial at load 23 measured a latency p95 of 119.5 ms: at that load the
  latency budget fails on this host.
- **This branch against main** (main 21ab1b6, before the drivers wrote samples; direct
  runs, order alternating). Graph, 6 pairs at load 9–27: the worst phase's frame p95,
  median per run, 0.68 vs 0.68 ms; the fifty refreshes' UI p95, median per run, 3.48 vs
  3.75 ms (CPU 2.38 vs 2.35 ms). Log flood, 10 pairs at load 13–20: latency p95 per run
  about 57 vs 58 ms; frame p95 1.46–6.72 ms vs 0.35–4.13 ms. The drivers are unchanged
  where they measure; the differences are noise.
- **The links phase** (informational; see ADR 0936 for what it led to).

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Samples from the in-app drivers (chosen)** | the drivers measure exactly what the budgets describe; no span per frame | two env vars and the ADR 0930 format | n/a |
| Trace spans per frame and per refresh, `from`/`to` metrics | a span per painted frame on the hottest path | thousands of span pairs per run to match | n/a |
| A separate xtask command per driver | same | two more harnesses beside perf-e2e | n/a |
| Leave the budgets unmeasured | — | nothing to do | budgets that only look like guarantees |

## Consequences
- The budgets on otp-lab-10k and log-flood-50k are checked by perf-e2e once the lead adds
  the scenarios. The graph scenario needs Elixir/OTP and takes about 14 minutes.
- `log.flood.latency` (p95 ≤ 100 ms) fails on this shared host at load ≥ 20, and
  `runtime.graph.layout` has the thinnest margin of the four. Both are meant for the
  reference machine (spec §13).
