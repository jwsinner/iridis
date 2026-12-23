# 1065 — `runtime.graph.layout` at its budget was the host, not a regression; a refresh matches old nodes in one ordered pass; the first view fits the graph's width

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch G, under spec §13.0 · **Tickets:** hardening G · **Related:** ADRs 0730, 0733, 0930, 0931

## Context
On a quiet host the lead measured `runtime.graph.layout` (scenario `graph-otp-lab-10k`: the
UI thread's work from a refreshed 10,000-worker tree to its new places, over 30 refreshes
that each start or stop 50 workers) at p95 4.0 ms against its 4 ms budget. Batch A
(ADRs 0930/0931, merged at 0dac4d2) had measured 2.5 ms.

Batch F also found the graph, at 1440×900, not fitted to the view when first shown: some
nodes sat past the right edge, under the inspector.

## Regression or noise
- **The code did not change.** `git diff 0dac4d2 f41093d -- crates/ide-ui/src/runtime_ui/graph`
  is empty; the 9 commits between touch other views.
- **The lead's own samples** (5 runs × 30 refreshes, one binary): runs 1–2 p95 1.78 and
  1.82 ms, runs 3–5 p95 4.12, 3.96 and 4.28 ms, with p50 up from 0.8–1.1 to 1.5–1.7 ms.
  The same binary doubled its time mid-session.
- **Paired, rotating 0dac4d2, main (f41093d) and this change**, release builds in the run
  image under Xvfb, `cargo xtask perf-e2e --scenario graph-otp-lab-10k --runs 2 --no-write
  --exe …`, 3 rounds, loads (1-minute) beside each:

Layout p50 / p95 (ms) over the round's 2 runs; frame p95; adopting p50 (µs, per run); load is
the 1-minute average at the round's start → end. g1 is this change before the first-view
fix, f2 the final build (arena limit, match and first view).

  | Round | Build | Load | Layout p50 / p95 | Frame p95 | Adopt p50 |
  |---|---|---|---:|---:|---:|
  | 1.1 | main | 4.2 → 2.1 | 1.1 / 1.9 | 1.6 | 728, 582 |
  | 1.1 | g1 | 2.1 → 1.6 | 1.0 / 1.9 | 1.5 | 411, 355 |
  | 1.1 | 0dac4d2 | 1.6 → 2.1 | 1.0 / 1.9 | 1.4 | 642, 675 |
  | 1.2 | g1 | 2.1 → 6.0 | 0.8 / 1.6 | 0.8 | 384, 347 |
  | 1.2 | 0dac4d2 | 6.0 → 1.4 | 0.8 / **4.0** | 0.7 | 570, 481 |
  | 1.2 | main | 1.4 → 1.3 | 0.9 / 2.8 | 1.9 | 713, 445 |
  | 1.3 | 0dac4d2 | 1.3 → 1.0 | 0.9 / **3.9** | 1.9 | 736, 521 |
  | 1.3 | main | 1.0 → 0.4 | 1.0 / 1.8 | 1.7 | 683, 613 |
  | 1.3 | g1 | 0.4 → 0.4 | 0.8 / 3.0 | 1.7 | 467, 244 |
  | 2.1 | f2 | 7.6 → 0.9 | 0.7 / 1.5 | 1.8 | 338, 312 |
  | 2.1 | main | 0.9 → 2.0 | 1.0 / 1.9 | 1.8 | 665, 536 |
  | 2.2 | main | 2.0 → 1.6 | 0.8 / 1.9 | 1.8 | 548, 513 |
  | 2.2 | f2 | 1.6 → 0.3 | 1.1 / 2.9 | 1.4 | 423, 445 |
  | 2.3 | f2 | 0.3 → 0.7 | 0.6 / 1.4 | 1.7 | 268, 353 |
  | 2.3 | main | 0.7 → 0.6 | 0.9 / 1.9 | 1.8 | 568, 562 |

  0dac4d2 and main carry the same graph code and both reach 2.8–4.0 ms in some rounds and
  1.8–1.9 ms in others. In f2's slow round (2.2) adopting stayed at 0.42–0.45 ms while the
  tidy layout's p95 doubled (0.9 → 1.9 ms) at a load of 0.3–1.6: the same code ran slower.

- **The tail is CPU time, not preemption.** In every run the driver's CPU-time p95
  (`ui_cpu_us`) equals the wall-time p95 within 1 %. The slow runs are slower work, not a
  thread waiting for a core. The 4 ms runs came at loads 1.0–6.
- **The host's clock moves.** The laptop runs the `intel_pstate` driver with the
  `powersave` governor, 0.8–4.8 GHz: a core's speed follows recent load, so the same work
  can take twice as long at a low load right after a busy minute, and the caches and
  memory bandwidth are shared with whatever else runs. That fits runs of one binary that
  are fast or slow as a whole (the lead's runs 1–2 against 3–5) rather than a few slow
  refreshes.
- **Conclusion: noise, not a regression.** On this host the metric's p95 is 1.6–2.8 ms in
  most runs, and a run now and then reaches 4 ms with the same binary.

## Where a refresh's time goes
The driver's breakdown (p50 on a quiet host): adopting the model 0.6–0.7 ms, the tidy layout
and placement 0.3–0.4 ms, colours and search under 0.1 ms. Adopting matched every new node
to the old model three times by key (restart flashes, nodes that left, the move animation:
about 30,000 map lookups at 10,000 nodes), each pass over the 200-byte nodes.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One ordered match per refresh (`GraphModel::match_old`): both models list nodes in the tree's walk order, so each node is usually the one after the last match. The guess is checked by key, and the map is asked only when it misses. Flashes, fades and the animation read the result** | adopting about −40 % (p50 0.51–0.67 → 0.27–0.45 ms, paired against main); one pass instead of three | the three loops read the same table | none | assumes keys unique within a model, which the selection and pins already need |
| B. Incremental layout: re-place only the changed supervisor's subtree | relayout from O(n) to O(changed) | a second layout path to keep equal to the tidy one | none | large; the tidy layout's contours cross subtrees |
| C. Raise the budget to 5 ms | none | a budget that passes on a busy host | none | hides a real regression of up to 25 % |
| D. Judge CPU time instead of wall time | none | the same tail (it is CPU time) | none | no gain |

For the first view. It was reproduced with the journey's path at 1440×900: `fixtures/otp`,
Run, Show Runtime, Graph, with the Files sidebar, the Console dock and the inspector open
(`docs/demo/img/hg-graph-first-view-before.png`). The canvas is 739×507 px and the 27-node
graph about 1,016×862 units, so a whole fit needs zoom 0.51. That is under the 0.6 at which
the graph opens fitted, so it opened at 80 % from its top left, and its fourth column (the
workers) ran past the right edge. It was not a missed fit: the fallback chose reading
distance over the whole graph.

| Option | Performance | UI polish |
|---|---|---|
| **When the whole graph would be under 0.6, open as wide as the canvas if that is 0.6–0.8 (every column, the tree's depth, in view; its breadth scrolls down), else 80 % as before** | O(1), once per first view; nothing on a refresh's path | each level of the tree in view, labels at 7.5 px or more; a supervision tree is deep in few levels and broad in many rows, so the width is the axis to fit (`hg-graph-first-view-after.png`, 67 %) |
| Fit whole down to the text zoom (0.5) | the same | the whole graph, but labels at about 6 px: unreadable on the first look |
| Leave it | none | the workers cut at the right edge |

Also, **the automatic first view is taken again when the canvas changes size, until the user
moves the camera** (pan, zoom, wheel, pinch, the minimap): the first prepaint can come before
a dock or the inspector has its width. It runs only on a change of size.

## Decision
- **A.** `match_old` in `model.rs`; `adopt` uses it (`matched`, `kept` buffers kept between
  refreshes). Behaviour is unchanged: the unit test checks it against `of_key` on a
  refresh that stops 50 workers from the middle and starts 50 new ones.
- **The first view fits the graph's width** when the whole graph would be too small to
  read (`first_zoom`, unit-tested), and **follows the canvas's size** while it is
  automatic (`cam_auto`).
- **The budget stays at 4 ms** (`perf/budgets.toml` unchanged). On a quiet host the
  margin is there: f2 measured p95 1.4–1.5 ms in 2 of its 3 rounds and 2.9 ms in the third, against main's 1.9 ms, with adopting at 0.27–0.45 ms (p50) against main's 0.51–0.67 ms. A p95 near 4 ms on this host is the
  host; rerun the scenario before reading it as a regression.

## Consequences
- The graph journey (`supervision-graph`) and the graph's unit tests pass unchanged.
- `runtime.graph.frame` is unaffected (p95 1.4–1.8 ms for f2 against main's 1.8 ms, budget 8 ms).

## How to overrule
- Revert `adopt` to the `of_key` loops; drop `match_old`.
- Make `first_zoom` return `FIRST_ZOOM` for the old first view; remove `cam_auto` (and its
  checks in `resized`).
