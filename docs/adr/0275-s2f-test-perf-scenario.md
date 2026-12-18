# 0275 — `s2f.test` in perf-e2e: an in-app save driver, `TestResultShown`, and the scenario TOML for the lead

**Status:** accepted (scenario proposed: perf/e2e.toml is protected; the lead applies it)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase D GUI, under spec §13.0 · **Tickets:** D-04 GUI ("`s2f.test` IDE overhead within budget in perf-e2e"), D-02 GUI (event → rendered result), C-05 GUI step 9

## Context
ADR 0256 set `s2f.test.ide` p95 ≤ 200 ms on `library` (applied in perf/budgets.toml) and left
the GUI scenario to this lane: save in `fixtures/library` with stale runs on, end at
`TestResultShown`, `mix test` as toolchain time. perf-e2e starts the app with a trace file
and quits at named phases; it cannot type or click. Two harness details matter:
- it judged budgets only for a metric's total, so a budget on `s2f.test.ide` was never
  checked (`ttw.*` budgets are on totals);
- under Xvfb without a window manager the window never becomes active, and GPUI caps an
  inactive window at 30 fps (ADR 0153), which adds up to 33 ms to "result drawn".

## Research
- `perf_edit` (ADR 0153) already drives the editor in-process from an environment variable
  and opts out of the inactive-frame cap; the same pattern needs no new harness feature.
- The phases exist: `save.issued` (editor save), `job.spawned`/`job.exited` (now marked by
  `ide_mix::jobs::Reservation::attach_run`/`finish`, the test job's process), and
  `save.test_result_shown` (marked after the frame that draws the ended run's result).
- Measured with the scenario below (release, Xvfb, 10 runs + 1 warm-up, perf-e2e itself):
  before the driver waited for Expert, the save landed while Expert compiled the project;
  `s2f.test.ide` p50 178.6 / p95 201.2 ms (CPU contention in spawn). With the wait:
  p50 161.5 / **p95 179.4 ms** (budget 200), `s2f.test` p50 709 / p95 940 ms, toolchain p50
  549 ms; `compile.redundant` 0 over 11 runs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. In-app driver `IRIDIS_PERF_S2F=1`: stale on for the run (not persisted); once the file is visible, tests ready, runs possible and Expert settled (≤ 60 s), type Enter at the top of the file and save; uncapped frames; scenario exits at `save.test_result_shown`. `IRIDIS_PERF_S2F=run-all` runs the suite instead (streaming measurement, ADR 0270)** | Measures the real path: editor save → scheduler → queue → spawn → stream → frame | One env var, same harness | — | The driver is code in the app (compiled always, inert without the variable) |
| B. Teach the harness to send input (xdotool) | Same path | Linux-only tool dependency, not on Windows | — | Flaky focus under Xvfb |
| C. Keep the gated core test only (ADR 0256) | Misses render and the UI thread | — | — | GUI regressions unseen |

## Decision
Option A, plus two small changes:
- **xtask** (`perf-e2e`): a budget on a split part (`<metric>.ide`, `<metric>.toolchain`) is
  judged like a total and gets its own table row (`judge`, unit test
  `split_parts_are_judged_against_their_budgets`). This makes the existing `s2f.test.ide`
  budget effective.
- **C-05 step 9:** when a phase in `IRIDIS_TRACE_EXIT_AFTER` is reached, the app calls
  `job_queue().scan_audit()` before writing the trace.

The exact text to append to `perf/e2e.toml` (validated: perf-e2e ran it from a copy of the file
mounted over `perf/e2e.toml`, with the result above):

```toml
# ---- Save to feedback, tests (Phase D, ADR 0275) ------------------------------------------
# IRIDIS_PERF_S2F=1: once the editor is visible, the test runner is ready and Expert has
# settled, the app turns on stale runs for this session (not persisted), inserts a newline at
# the top of the given file, saves it, and quits when the stale run's result is drawn.
# s2f.test.ide is the IDE overhead (debounce, queue grant, spawn, result streaming, render);
# the `mix test` process (compile included) is toolchain time (ADR 0111). Warm: the warm-up
# run builds _build/test.
[[scenario]]
name = "s2f-library"
description = "save to test result: stale run after an edit to lib/sample_bank/account.ex"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}", "{project}/lib/sample_bank/account.ex"]
project = "fixtures/library"
state = "warm"
env = { IRIDIS_TRUST_FOR_PERF = "1", IRIDIS_PERF_S2F = "1" }
fixture = "library"
runs = 10
warmup = 1
timeout_s = 300
exit_after = "save.test_result_shown"

[[scenario.metric]]
name = "s2f.test"
from = "save.issued"
to = "save.test_result_shown"
toolchain = [["job.spawned", "job.exited"]]
requires_toolchain = true
```

## Reasoning
1. **Performance.** The metric covers every IDE stage between the keystroke's save and the
   frame that shows the result, on the real binary; the budget is now enforced by the same
   tool that measures it. Waiting for Expert to settle measures the steady state a user saves
   in, not a startup race; the cap opt-out removes a 30 fps artefact of Xvfb.
2. **Developer experience.** `just perf-e2e` (or `cargo xtask perf-e2e --scenario
   s2f-library`) reports `s2f.test`, `.ide`, `.toolchain` and the budget verdict; no new tool.
3. **UI polish.** The scenario's end point is the drawn result (after the frame), the moment
   the user sees it.

## Consequences
- The driver edits the scenario's copy of `account.ex` (one newline per run, warm state).
- `run-all` mode is a manual measurement (docs/perf/d-gui.md), not a scenario.
- If Expert never settles, the driver goes on after 60 s (the run then includes contention).

## How to overrule
Drop the Expert wait in `Workspace::maybe_drive_s2f`, use `state = "cold"`, or remove the
part rows from `xtask/src/perf/e2e.rs::run` (budgets on parts are then ignored again).
