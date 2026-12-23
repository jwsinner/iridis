# E-06 — Interactive supervision graph: frame and refresh cost at 10,000 processes

Ticket E-06. Proposed budgets: `runtime.graph.frame` (p95 ≤ 8 ms) and
`runtime.graph.layout` (p95 ≤ 4 ms), on fixture `otp-lab-10k`. Crate: `ide-ui`
(`runtime_ui/graph/`).

Decisions:
- [ADR 0724](../adr/0724-graph-canvas-painting.md): painting, culling and levels of
  detail;
- [ADR 0730](../adr/0730-graph-perf-budgets-proposal.md): the metrics, the driver and the
  proposed TOML;
- [ADR 0733](../adr/0733-graph-model-build-off-thread.md): models built on a worker, and
  shared strings.

> Agent measurements, informational (tickets §3.5). Machine: i7-11850H (8C/16T), 32 GiB,
> Ubuntu 24.04, Linux 6.8. Docker `iridis-linux-run:spike` under Xvfb 1440×900×24,
> lavapipe, release builds, Elixir 1.20.5 / OTP 29.2. `fixtures/otp` with
> `OTP_LAB_WORKERS=10000`. The host is shared with other lanes. Each run's 1-minute load
> average (before → after) is given; it varied from 20 to 80 during this work.

## How to run

```sh
cargo build --release -p ide-ui --bin iridis
OTP_LAB_WORKERS=10000 IRIDIS_TRUST_FOR_PERF=1 HEX_OFFLINE=1 \
IRIDIS_PERF_GRAPH=measure IRIDIS_PERF_GRAPH_CHILDREN=10000 \
IRIDIS_PERF_GRAPH_OUT=/tmp/graph.json target/release/iridis fixtures/otp
# then read /tmp/graph.json, or the "perf: graph:" lines in <data dir>/logs/iridis.log
```

The driver does the following:
1. It starts the lab with **Run**, opens SUPERVISION → **Graph**, and opens every group
   page. All 10,000 workers are then in the model, 10,018 nodes in all.
2. It checks the graph against the tree view's rows.
3. It runs four camera phases of 240 frames each:
   - *dots*: zoom 0.05, the whole graph as a dot raster;
   - *cards*: zoom 0.3;
   - *text*: zoom 1.0;
   - *sweep*: from the whole graph fitted in view to zoom 1.5 and back, across every level
     of detail.
4. It runs two kinds of refresh:
   - **fifty**: 30 rounds. Each starts 50 workers under WorkerSup (through Evaluate in
     the dev run) or stops 50, then refreshes.
   - **subtree**: four workers are killed at once. That exceeds WorkerSup's restart
     intensity, so WorkerSup itself restarts with 10,000 new workers.

Frame time is the canvas element's prepaint and paint, plus `GraphView::render`. Refresh
time is the UI thread's work from a new tree to its new places. Both are recorded as wall
time and, on Linux, as the UI thread's CPU time.

## Final numbers (load 43 → 22)

**Same tree as the tree view:** of the tree view's 10,048 rows, 10,017 are graph nodes.
The other 31 are under applications the graph folds by default (OTP's and Elixir's own),
and none are missing.

| Camera phase | Quads / texts | Wall p50 | Wall p95 | Wall max | CPU p95 |
|---|---|---|---|---|---|
| dots (0.05) | 271 / 0 | 0.19 ms | 0.30 ms | 0.41 ms | 0.29 ms |
| cards (0.3) | 574 / 0 | 0.23 ms | 0.34 ms | 0.39 ms | 0.34 ms |
| text (1.0) | 211 / 30 | 0.28 ms | 0.41 ms | 0.91 ms | 0.40 ms |
| sweep | 177 / 0 at the end | 0.27 ms | **0.74 ms** | 1.62 ms | 0.73 ms |

| Refresh | n | UI wall p50 | UI wall p95 | UI CPU p95 | Adopt p95 | Relayout p95 | Worker build p50 / p95 |
|---|---|---|---|---|---|---|---|
| fifty (50 nodes arrive or leave) | 30 | 1.55 ms | **3.73 ms** | 2.47 ms | 1.50 ms | 1.03 ms | 4.2 / 9.4 ms |
| subtree (10,000 new workers) | 6 | 1.33 ms | 2.06 ms | 1.95 ms | 1.13 ms | 0.85 ms | 3.5 / 4.7 ms |

## How it got there

| Run | Load | What changed | Refresh p95 on the UI thread |
|---|---|---|---|
| 1 | 68 → 53 | first version; "refresh" = 50 killed workers | 19.4 ms (build p95 18.6) |
| 2 | 58 → 34 | breakdown logged | 13.1 ms |
| 3 | 29 → 37 | shared sibling strings, interned long strings, reused buffers, fast hasher, PID matched apart | 6.4 ms |
| 4 | 63 → 44 | every rebuild logged: the killed workers took **WorkerSup itself** down (default intensity 3 in 5 s), so each round was a whole-subtree restart and not 50 nodes | — |
| 5 | 55 → 37 | driver: real 50-node rounds (start or stop 50) | 9.0 ms (build p95 7.3 ms) |
| 6 | 81 → 63 | **builds on a worker** (ADR 0733) | 6.6 ms |
| 7 | 62 → 67 | graph checked against the tree view | 24 ms (relayout p95 8.4 ms: scheduler) |
| 8 | 43 → 22 | CPU time recorded | **3.7 ms (CPU 2.5 ms)** |

On its own, the model build (`cargo test --release -p ide-ui -- --ignored graph_build_10k
--nocapture`, 10,107 nodes) went from p50 2.6 ms to p50 1.5 ms (p95 2.3) at load 15 to
22. At load 37 to 43 it was p50 3.4 ms: on this host, wall times roughly double with the
load.

Run 4 also found a real bug. When a supervisor's refresh failed because it had exited,
the graph replaced its 10,000 children with one notice for a refresh, then faded them all
back in. The graph now keeps the children it last listed, which the tree marks as exited,
and adds a "Could not refresh children" notice (ADR 0733).

## Open

- Confirm both budgets on an unshared host, as P-07 did. On this host the layout's wall
  time follows the load, but its CPU time stays under 4 ms.
- A perf-e2e scenario could run `IRIDIS_PERF_GRAPH=measure` and read the JSON. That is
  not done: the budgets are proposed, and the lead applies them.
