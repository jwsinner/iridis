# 0403 — `warm-phoenix` perf-e2e scenario: the first run after warm-on-open, driven by `IRIDIS_PERF_WARM`

**Status:** proposed (`perf/e2e.toml` is a protected path; the exact text is below). The markers and the driver are in the code and accepted.  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-08 GUI, under spec §13.0 · **Tickets:** C-08 (checklist item 6), budget `warm.first_run` (ADR 0314)

## Context
ADR 0314 put the `warm.first_run` budget (p95 ≤ 1500 ms, fixture `phoenix`) on the
`warm_on_open` example until the GUI wires C-08. It asked for a perf-e2e scenario
`warm-phoenix` with two new markers around the first user run. The phoenix fixture's deps
are not committed, and perf runs must never reach hex.pm.

## Decision
1. **Markers** (appended, nothing renumbered): `Phase::RunFirstRunStart = 33`
   (`run.first_run_start`) and `Phase::RunFirstRunDone = 34` (`run.first_run_done`) in
   `ide-perf`.
2. **Driver** `IRIDIS_PERF_WARM` (read like the other `IRIDIS_PERF_*` drivers in
   `crates/ide-ui/src/perf.rs`). `1` (any value but `off`) turns the warm-up on for the
   session, with default `WarmSettings`. `off` turns it off. Either way the user setting is
   ignored. When the warm-up has finished successfully (or at once when it is off or has
   nothing to do), the driver acts as the user:
   - submits `mix run -e IO.puts(:iridis_first_run)` as an `Origin::User` job with the
     probe's build path, exactly as Mix: Run Task… would, and gives it a RUN dock row;
   - marks `run.first_run_start` at the submit and `run.first_run_done` at the job's
     `Finished`.

   A failed warm-up quits without the marker, so the run fails loudly instead of measuring
   a cold compile.
3. **Scenario.**
   - **State:** `state = "cold"` on `project = "fixtures/phoenix"`. The harness's copy keeps
     `deps/` across runs and deletes `_build` and `.expert` before each run.
   - **Each measured run:** opens the fixture trusted (`IRIDIS_TRUST_FOR_PERF=1`), lets the
     warm-up compile `dev` from scratch, then times the first run.
   - **Warm-up run:** also fetches the deps through the warm-up's own `mix deps.get`, with
     `HEX_OFFLINE=1` against the runner's Hex cache (`HEX_HOME`). With no local mirror it
     fails at the warm-up, and never goes to hex.pm.
4. **Measured** on Linux (Xvfb, llvmpipe, `--exe` release build, 5 runs + 1 warm-up),
   branch `ticket/c-08-c-13-gui`:

   | Metric | p50 (ms) | p95 (ms) | Budget |
   |---|---:|---:|---|
   | `warm.first_run` (warm-up on) | 454.6 | 904.5 | p95 ≤ 1500: ok |
   | `launch → run.first_run_done` (warm-up on, information) | 12 346.6 | 12 821.7 | — |
   | first run with `IRIDIS_PERF_WARM=off` (a cold compile, 3 runs, deps pre-seeded) | 12 692.8 | 13 888.6 | — |

   The warm-up turns a 12.7 s first run into 0.45 s. The run's remaining time is the BEAM
   booting, plus `mix run` loading the compiled app and printing.

### Proposed text for `perf/e2e.toml` (append after the Phoenix scenarios)

```toml
# First run after warm-on-open (C-08, ADRs 0310/0311/0314/0403): phoenix opened trusted with
# the warm-up on (IRIDIS_PERF_WARM=1); when the warm-up has compiled _build/dev the driver
# starts `mix run` as the user would and marks run.first_run_start / run.first_run_done.
# Cold state: each run deletes _build (the copy keeps deps/), so every measured run's
# warm-up compiles from scratch. The warm-up run fetches the deps with `mix deps.get`
# offline (HEX_OFFLINE=1) from the runner's Hex cache (HEX_HOME): never hex.pm. Needs
# Elixir/OTP on PATH (skipped with a note otherwise) and a Hex cache holding the
# fixtures/phoenix/mix.lock packages.
[[scenario]]
name = "warm-phoenix"
description = "first run after warm-on-open: phoenix opened trusted with the warm-up on; the first `mix run` starts once it is done"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}"]
project = "fixtures/phoenix"
state = "cold"
env = { IRIDIS_TRUST_FOR_PERF = "1", IRIDIS_PERF_WARM = "1", HEX_OFFLINE = "1" }
fixture = "phoenix"
runs = 5
warmup = 1
timeout_s = 300
exit_after = "run.first_run_done"

[[scenario.metric]]
name = "warm.first_run"
from = "run.first_run_start"
to = "run.first_run_done"
requires_toolchain = true
```

With this scenario in place, the `warm_on_open` example stops being the measurement named
in `perf/budgets.toml`'s comment for `warm.first_run`. The comment can then read "Measured by
the perf-e2e scenario `warm-phoenix`". `warm.yield.handover` stays on the example: a
scripted click during a warm compile does not show the hand-over any better.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Driver in the app, scenario on `fixtures/phoenix` cold (chosen)** | Measures the real path: setting → warm-up → queue → `_build/dev` → user job | Same harness and fixture as the budget | The number the user feels |
| B. Keep the `warm_on_open` example only | — | Never sees the GUI's start point or build path | — |
| C. `fixture_project = "phoenix-with-deps"` | No deps step | A different app than the budget's fixture | — |
| D. A `prime` step that runs `mix deps.get` in the harness | — | New harness schema for one scenario; the warm-up already does it | — |
| E. Measure from the warm-up's start | Mixes compile time into the budget | The budget is about the run, ADR 0314 | — |

## Consequences
- The runner needs a Hex cache with the phoenix lock's packages (one online `mix deps.get`
  of `fixtures/phoenix` fills it once), or a mirror copied into `HEX_HOME`.
- Each measured run costs a full `dev` compile (~11–13 s here), so the scenario takes about
  70 s.

## How to overrule
Change `warm_driver_ready` in `crates/ide-ui/src/workspace_warm.rs` or `warm_driver` in
`crates/ide-ui/src/perf.rs`; the scenario text above.
