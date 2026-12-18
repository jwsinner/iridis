# 0346 — perf-e2e measures the runtime refresh from the GUI: an in-app driver, the scenario `runtime-otp-lab-10k`, and the TOML for the lead

**Status:** accepted (the lead applied the scenario, budget comment and manifest text at merge, adding a note on the software-renderer miss; ticket P-07)
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase E GUI, under spec §13.0 · **Tickets:** E-02 GUI (checklist step 8), budgets `runtime.refresh.incremental` (10 ms p95) and `runtime.refresh.full` (25 ms p95) on fixture `otp-lab-10k`

## Context
The two budgets (ADR 0297) are now measured by the gated test
`phase_e::e02_ten_thousand_processes_limits_and_refresh_cost`. That test calls the core's
refresh functions directly. Step 8 asks for the GUI's own refresh span instead: the
request on the UI thread, the worker, and the models swapped back. perf-e2e measures the
time between two trace phases of the app, so the app needs phases at the start and end of
a refresh. It also needs a way to run a refresh without a user: a driver, as `s2f.test`
has (ADR 0275).

What the GUI does per Refresh (ADR 0340): the tree job and the process-table job run on
two workers, and each swaps its model in on the UI thread. In the first version each
part's swap notified the view. The frame drawing the first part then held the UI thread
while the second part waited to be applied: on llvmpipe, `incremental` p95 was 21.5 ms
with the second part's worker done at 9.8 ms. Now one Refresh is a group: each model is
swapped in as it arrives, and the view is notified once, when the last part is in.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `IRIDIS_PERF_RUNTIME=1` drives the app: Run once trusted and runnable; when the project's application runs, a full refresh (new models: tree to depth 8 and the 2,000-row table), 300 ms later an incremental one, then Stop and quit. Phases `runtime.refresh.{full,incremental}.{start,end,drawn}`; `end` = both models applied on the UI thread (the budget's definition), `drawn` = after the frame showing them (informational)** | Measures the GUI path exactly as a user's Refresh runs it | Same pattern as `IRIDIS_PERF_S2F`; seven phases in ide-perf (25–31) | — | `drawn` includes Xvfb's presentation (see the findings) |
| B. End the span at `drawn` and budget that | Includes the renderer and Xvfb presentation | — | — | On this machine ~50 ms of presentation on both renderers: the budget would measure Xvfb |
| C. Keep the gated test as the source | Misses the GUI's queueing, swap and notify | Nothing to add | — | Step 8 not done |
| D. A synthetic driver through the gpui-kit driver (clicks) | Adds input dispatch and driver latency | Needs accessibility labels on the view | — | Debug builds only (the driver is off in release) |

## Decision
Option A.

- `ide-perf`: phases `runtime.attached` (25), `runtime.refresh.full.start/end` (26, 27),
  `runtime.refresh.incremental.start/end` (28, 29), `runtime.refresh.full.drawn` (30) and
  `runtime.refresh.incremental.drawn` (31). The lead may need to renumber them if P-06's
  `index.workspace_ready` lands first. Phase names are what traces and e2e.toml use, so a
  renumbering changes nothing else.
- `ide-ui`: `perf::runtime_driver()` and the driver steps in `workspace_runtime.rs`. The
  run is stopped before the app writes its trace and quits, so no VM outlives a scenario
  run.
- `xtask perf-e2e --scenarios-file <toml>` runs scenarios from another file, so a new
  scenario can be tried before it enters the protected file. The table below was measured
  with a copy of perf/e2e.toml plus the scenario.

### Measured (release, 10 runs + 1 warm-up, load average 19–30 on 16 cores)

| Renderer | `runtime.refresh.full` p50 / p95 | `runtime.refresh.incremental` p50 / p95 | `.full.drawn` p50 | `.incremental.drawn` p50 |
|---|---:|---:|---:|---:|
| llvmpipe (default) | 14.8 / 26.5 ms | 4.9 / 24.1 ms | 100.8 ms | 67.8 ms |
| Intel UHD (`--gpu intel`) | 13.2 / 20.7 ms | 5.8 / 8.5 ms | 96.4 ms | 67.9 ms |

Per part, from the app log of one run: the full tree refresh (11 CHILDREN answers, 536
rows) takes 7.6 ms on the worker, the 2,000-row table 13.4 ms. The incremental tree takes
1.6–7.6 ms (1 to 8 of 11 supervisors unchanged), the table delta 4.3 ms. Their p50s are
within both budgets. On this loaded machine the p95s are over them on llvmpipe, and both
are within them on the Intel GPU. The frame that shows the change starts within 1 ms of
the swap. The next frame request comes about 48 ms later on both renderers, which is
Xvfb's software presentation and not the view (ADR 0331: Xvfb has no DRI3). That is why
`.drawn` is informational.

### Proposed text

Append to `perf/e2e.toml`:

```toml
# ---- Runtime workspace refresh from the GUI (Phase E GUI, ADR 0346) -----------------------
# fixtures/otp with 10,000 workers under OtpLab.WorkerSup (about 10,100 processes), run with
# the helper (Run). IRIDIS_PERF_RUNTIME drives the app: once the project's application runs,
# a full refresh (empty models: the supervision tree expanded to depth 8 under the scale
# guard, and the 2,000-row process table), then 300 ms later an incremental one (the tree
# with `if_unchanged`, the process table as a delta). Each span runs from the request on the
# UI thread to both models applied there (the budget's "request to applied model");
# `.drawn` adds the frame that shows them (informational: the renderer's cost). The run is
# stopped before the app quits. Warm: the warm-up run compiles _build and installs the
# helper.
[[scenario]]
name = "runtime-otp-lab-10k"
description = "runtime workspace: full and incremental refresh of the 10,000-worker lab VM"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}"]
project = "fixtures/otp"
state = "warm"
env = { IRIDIS_TRUST_FOR_PERF = "1", IRIDIS_PERF_RUNTIME = "1", OTP_LAB_WORKERS = "10000" }
fixture = "otp-lab-10k"
runs = 10
warmup = 1
timeout_s = 300
exit_after = "runtime.refresh.incremental.drawn"

[[scenario.metric]]
name = "runtime.refresh.full"
from = "runtime.refresh.full.start"
to = "runtime.refresh.full.end"
requires_toolchain = true

[[scenario.metric]]
name = "runtime.refresh.incremental"
from = "runtime.refresh.incremental.start"
to = "runtime.refresh.incremental.end"
requires_toolchain = true

[[scenario.metric]]
name = "runtime.refresh.full.drawn"
from = "runtime.refresh.full.start"
to = "runtime.refresh.full.drawn"
requires_toolchain = true

[[scenario.metric]]
name = "runtime.refresh.incremental.drawn"
from = "runtime.refresh.incremental.start"
to = "runtime.refresh.incremental.drawn"
requires_toolchain = true
```

In `fixtures/manifest.toml`, fixture `otp-lab-10k`, replace the `produced_by` line with:

```toml
produced_by = "perf-e2e scenario runtime-otp-lab-10k (GUI refresh span, ADR 0346); also ide-runtime gated test phase_e::e02_ten_thousand_processes_limits_and_refresh_cost"
```

In `perf/budgets.toml`, in the comment above the `runtime.refresh.incremental` budget,
replace these three lines:

```toml
# applies to each. Measured by the ide-runtime gated test
# `phase_e::e02_ten_thousand_processes_limits_and_refresh_cost` until a perf-e2e scenario
# records the GUI's refresh span.
```

with:

```toml
# applies to each. Measured by perf-e2e scenario runtime-otp-lab-10k from the GUI's refresh
# span (request on the UI thread to both models applied; ADR 0346); the ide-runtime gated
# test `phase_e::e02_ten_thousand_processes_limits_and_refresh_cost` measures the core alone.
```

The budgets stay as they are (10 and 25 ms p95). The GUI's p50 is about half of each, so
there is no case for tightening. The p95 on a loaded shared machine is the risk to watch.

## Consequences
- `cargo xtask perf-e2e --scenario runtime-otp-lab-10k` needs `elixir` on PATH (the
  scenario's metrics are `requires_toolchain`). Ten runs take about 25 s.
- The helper is installed into the app's cache directory (`$XDG_CACHE_HOME/Iridis`), as in
  normal use.
