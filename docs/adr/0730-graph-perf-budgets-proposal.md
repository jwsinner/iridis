# 0730 — Proposed budgets `runtime.graph.frame` and `runtime.graph.layout`, and the `IRIDIS_PERF_GRAPH` driver

**Status:** accepted. Lead note (2026-12-23, E-06 merge): both budgets applied unchanged to `perf/budgets.toml`, and `otp-lab-10k` lists them in `fixtures/manifest.toml`. `runtime.graph.layout` (p95 3.7 ms against 4.0) is to be re-measured on an unshared host in the hardening window before it is treated as passing. A perf-e2e scenario running `IRIDIS_PERF_GRAPH=measure` is a follow-up.
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** ADR 0724 (painting), ADR 0733 (builds off the UI thread), ADR 0346 / 0391 (refresh spans), A-12 (lab VM)

## Context
The ticket asks for two new budgets at 10,000 processes:
- pan and zoom frame work, p95 ≤ 8 ms;
- the relayout after a refresh that changes 50 nodes, p95 ≤ 4 ms.

They need a definition that can be measured, a fixture, and a driver.

## Decision
- **`runtime.graph.frame`** is the canvas's own work per frame, in microseconds:
  - the canvas element's prepaint and paint (culling, shaping on a cache miss, quads,
    paths, text, minimap, accessibility nodes);
  - plus `GraphView::render`.
  - It does not include GPUI's layout of the surrounding UI, or the GPU.
  - It is measured with every group page open, so all 10,000 nodes are in the model,
    over four scripted camera phases of 240 frames each, and the p95 of each phase is
    taken:
    - *dots*: zoom 0.05, the whole graph in view as a dot raster;
    - *cards*: 0.3, cards without text;
    - *text*: 1.0, cards with text;
    - *sweep*: a zoom sweep across the levels of detail, which reshapes text.
  - The budget applies to the worst phase.
- **`runtime.graph.layout`** is the UI-thread work from a new tree to its new places:
  - adopting the model (restart flashes, fades, animation, selection);
  - the tidy layout and placement, if the structure changed;
  - colours and search.
  - Since ADR 0733 the model build itself runs on a worker for graphs of 1,500 nodes or
    more. Its latency is reported (`build_us`) but not budgeted. It never blocks a frame.
  - It is measured over 30 refreshes. Each one starts 50 workers under the lab's
    WorkerSup or stops 50 of them, so 50 nodes arrive or leave.
- **Driver:** `IRIDIS_PERF_GRAPH=measure` with `OTP_LAB_WORKERS=10000`,
  `IRIDIS_PERF_GRAPH_CHILDREN=10000` and `IRIDIS_TRUST_FOR_PERF=1`. It:
  - starts the lab with Run and opens the graph;
  - checks the graph against the tree view's rows;
  - runs the four camera phases;
  - runs the two kinds of refresh: "fifty", and "subtree", where four workers are killed
    and WorkerSup itself restarts with 10,000 new workers;
  - writes `IRIDIS_PERF_GRAPH_OUT` as JSON;
  - logs `perf: graph: …` lines.
  - The other modes (`overview`, `search`, `metric`, `flash`) set up the README
    screenshots. `flash` kills `OtpLab.Config` and logs the restart it flashed.
  - The 50-worker changes use Evaluate in the dev run, like Kill (ADR 0728), and only
    under `IRIDIS_PERF_GRAPH`.

## Measurements
Agent measurements, informational (tickets §3.5). The host is an i7-11850H (8 cores, 16
threads) with 32 GiB, shared with other lanes. Each run used a release build in Docker
`iridis-linux-run:spike` under Xvfb 1440×900 (lavapipe), with Elixir 1.20.5 / OTP 29.2.
The driver records wall time and, on Linux, the UI thread's CPU time
(`CLOCK_THREAD_CPUTIME_ID`). CPU time is the work itself; wall time also counts the
scheduler taking the thread away on a busy host. Full tables, and the earlier runs at
load 30 to 80, are in `docs/perf/e-06-graph.md`.

Final run, with 10,018 nodes in the model and the 1-minute load average falling from 43
to 22:

| Metric | p50 | p95 | max | Proposed |
|---|---|---|---|---|
| frame, *dots* | 0.19 ms | 0.30 ms | 0.41 ms | |
| frame, *cards* | 0.23 ms | 0.34 ms | 0.39 ms | |
| frame, *text* | 0.28 ms | 0.41 ms | 0.91 ms | |
| frame, *sweep* (worst) | 0.27 ms | **0.74 ms** | 1.62 ms | ≤ 8 ms |
| layout, 50 nodes changed, UI thread, wall | 1.55 ms | **3.73 ms** | 4.86 ms | ≤ 4 ms |
| the same, CPU | 1.55 ms | 2.47 ms | 3.03 ms | |
| layout, the 10,000-worker subtree restarted, UI thread | 1.33 ms | 2.06 ms | 2.06 ms | |
| model build on the worker, 50 nodes changed (not budgeted) | 4.2 ms | 9.4 ms | 9.7 ms | |

- The frame phases are an order of magnitude inside 8 ms. In earlier runs at load 35 to
  80 the worst phase's p95 stayed between 1.0 and 1.3 ms.
- The layout's wall-time p95 depends on the load:
  - 3.7 ms in the final run;
  - 6.6 ms at load 63 to 80, and 24 ms in one run at load 62 to 67 (CPU time was not
    recorded yet in those runs);
  - CPU p95 2.5 ms in the final run.
- The 4 ms proposal holds for the work. It should be confirmed on the perf machine when
  it is not shared, as the P-07 numbers were.

## Proposed `perf/budgets.toml` change (protected path; for the lead)
```toml
# Interactive supervision graph (E-06, ADRs 0724, 0730, 0733) on the 10,000-worker lab VM
# (fixtures/otp with OTP_LAB_WORKERS=10000), release build: the graph canvas's prepaint +
# paint + render per frame, every group page open, worst of four scripted camera phases
# (dots, cards, text, a level-of-detail sweep; 240 frames each). Measured by
# IRIDIS_PERF_GRAPH=measure (IRIDIS_PERF_GRAPH_CHILDREN=10000); E-06 measured p95 0.74 ms
# (worst phase) on a shared host.
[[budget]]
metric = "runtime.graph.frame"
fixture = "otp-lab-10k"
percentile = 95
unit = "ms"
threshold = 8.0

# Same VM and driver: UI-thread work from a refreshed tree to its new places (adopting the
# model, tidy layout and placement, colours and search; the model build runs on a worker,
# ADR 0733), over 30 refreshes that each start or stop 50 workers. E-06 measured p50 1.6 ms
# and p95 3.7 ms (CPU p95 2.5 ms) on a shared host; to be confirmed on an unshared one.
[[budget]]
metric = "runtime.graph.layout"
fixture = "otp-lab-10k"
percentile = 95
unit = "ms"
threshold = 4.0
```

## Alternatives considered
- **Including the model build in `runtime.graph.layout`.** It no longer blocks a frame
  (ADR 0733). Budgeting it would measure the worker pool's scheduling on a shared host.
  Its latency is reported instead.
- **GPUI's whole frame time.** That includes the toolbar, the details pane and the
  renderer, which other budgets own. The graph's own work is what E-06 can change.
- **A pure-Rust benchmark only.** The `graph_build_10k` and `ten_thousand_nodes_…` tests
  cover the algorithms. The budgets are about the app, so the driver runs the app.

## Consequences
- `perf/budgets.toml` gains two entries when the lead applies them. `cargo xtask perf
  check-budgets` validates the file, not the numbers. The numbers come from the driver
  until perf-e2e grows a graph scenario. That scenario would be a follow-up: run
  `IRIDIS_PERF_GRAPH=measure` and read the JSON.
