# 0733 — Graph model: large graphs are built on a worker; builds share strings and buffers

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** ADR 0722 (stable keys), ADR 0730 (budgets), ADR 0390 (quiet refreshes)

## Context
Each refresh that changes the tree gives the graph a new `SupervisionTree`. The graph
rebuilds its model from it: nodes, stable keys, labels, search text and indexes. At
10,000 nodes the first version did this on the UI thread. It took 5 to 20 ms per
refresh on the 10,000-worker lab, measured under machine load 35 to 60 on 16 threads.
That is more than a 120 Hz frame, and it happened on every auto-refresh. Most of the cost
was per node:
- three strings per node (label, detail, search text), with the search text lowercased
  twice;
- SipHash for three indexes;
- the indexes and vectors grown from empty on every build;
- `SupervisionTree::sym` called five times per worker, each with a UTF-8 check.

## Decision
- **Large graphs are built on a worker on refresh.** For a model of 1,500 nodes or more
  (`ASYNC_MIN`), a new tree's model is built on GPUI's background executor, from a copy
  of the view state (collapsed nodes, open pages, focus). The frame keeps the current
  model until the new one is ready. The UI thread then adopts it: restart flashes, fading
  cards, the move animation, the selection by key, then relayout, colours and search.
  - A view change (expand, collapse, page, focus, orientation) is still built at once,
    on the UI thread, because the user is waiting for it.
  - A generation number drops a worker's result if the view changed while it was being
    built.
  - Small graphs are built at once, as before, so tests and screenshots are
    deterministic.
- **Builds share strings and buffers:**
  - Consecutive siblings with the same symbols and application share label, module and
    search text. A DynamicSupervisor's 10,000 workers have one of each.
  - Longer strings are interned across builds. Short ones are inline in `SharedString`,
    which is a `SmolStr` of up to 23 bytes.
  - The PID is no longer part of the search text. `light` matches it separately, only
    for queries with a digit.
  - The model is built into the previous model's buffers (`spare`).
  - The three indexes use a multiplicative hasher. Their keys are already hashes, PIDs
    or tree indices from our own VM.
- **A failed refresh keeps the children it listed.** When a supervisor's refresh fails,
  for example because the supervisor died, the graph keeps its last children and adds a
  "Could not refresh children" notice. The tree marks those children as exited. The
  graph no longer drops 10,000 cards for one refresh and fades them back in on the next.

## Results
Lab with 10,000 workers, release build, Docker under Xvfb, machine shared with other
lanes. Full numbers are in `docs/perf/e-06-graph.md`.
- **Model build alone** (`graph_build_10k`, 10,107 nodes):
  - before: p50 2.6 ms at load 15;
  - after: p50 1.5 ms (p95 2.3) at load 22, and p50 3.4 ms (p95 3.9 to 4.4) at load 40.
- **In the GUI, a refresh that adds or removes 50 workers:**
  - before: 5 to 11 ms on the UI thread, under load 35 to 60;
  - after: UI-thread p50 1.6 ms and p95 3.7 ms (CPU p95 2.5 ms), under load 43 to 22.
    The build itself, p50 4.2 ms, runs on the worker.

## Alternatives considered
- **An incremental model** (patching only the changed supervisor's span). The forest's
  breadth-first order makes a span patch shift every later index, and E-02's incremental
  tree already gives a whole new tree. A worker build is simpler and removes the cost
  from the frame entirely.
- **Building on the worker always.** Expanding a node would then show one stale frame.
  User actions stay synchronous.
- **Lazily formatted details (PID text at paint).** Not needed once short strings are
  inline. The detail line is also what accessibility reads.

## Consequences
- A large graph shows a refresh one worker build later, a few milliseconds.
- `GraphStats` has a `build_us` series (worker) apart from `refresh_us` (UI thread). The
  latter is the `runtime.graph.layout` metric proposed in ADR 0730.
