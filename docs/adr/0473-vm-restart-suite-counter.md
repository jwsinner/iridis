# 0473 — `vm.restart` suite counter: a VM start beyond the first in a perf-e2e run is a regression

**Status:** accepted by the lead at the C-10 merge (2026-12-19); scenario, budget and manifest text applied.
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-10, under spec §13.0 · **Tickets:** C-10

## Context
C-10's acceptance says there is no VM restart in the end-to-end suite unless the user asked
for one. The suite already counts one regression event this way: `compile.redundant` (a
compile the IDE caused that the user did not ask for). Its budget is 0 on the `e2e-suite`
harness fixture, and it is summed over every run of every scenario.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Mark `run.vm_started` at every runtime/run-configuration VM start; the suite counts starts beyond the first per run (chosen)** | One mark per VM start (a relaxed atomic and a timestamp) | Same shape as `compile.redundant`: one table row in the harness, a budget of 0 | — | A scenario that legitimately starts two VMs must say so (none does) |
| B. Count `run.vm_started` and budget "≤ number of runs" | Same | A budget that depends on the suite's size: useless as a gate | — | — |
| C. Only check `s2f.app` ends via the same VM's pid | Already true (ADR 0470) | Covers one scenario, not the suite | — | Misses restarts elsewhere |

## Decision
A.

1. **Marker:** `Phase::RunVmStarted = 41` (`run.vm_started`), appended to `ide-perf`.
   - Marked by the runtime service just before `RuntimeEvent::Started` (Run, Run in IEx,
     Debug), and by the terminal panel when it starts a long-running run configuration.
   - Not marked by jobs (`mix compile`, `mix test`): they are not the user's running app.
2. **Harness:** `SUITE_COUNTERS` (in `xtask/src/perf/e2e.rs`) gets a fourth column, the
   events each run may have. `compile.redundant` keeps 0. The new row is
   `("vm.restart", "e2e-suite", "run.vm_started", 1)`: per run, `counted = events − 1`
   (saturating), summed over the suite. A run that starts its VM once counts 0.
   `s2f-app-phoenix` starts `mix phx.server` once per run.
3. **Proposed protected text** (the lead applies it):

`perf/budgets.toml`, after the `compile.redundant` budget:

```toml
# A VM start beyond the first in one perf-e2e run (C-10, ADR 0473): saving, recompiling and
# the code reloader never restart the user's VM. Counted from `run.vm_started` over the suite.
[[budget]]
metric = "vm.restart"
fixture = "e2e-suite"
unit = "count"
threshold = 0.0
```

`fixtures/manifest.toml`, fixture `e2e-suite`:

```toml
spec = "§3.2 compile.redundant; C-10 vm.restart"
budgets = ["compile.redundant", "vm.restart"]
```

## Consequences
- **Before the budget lands:** the harness reports `vm.restart` like `compile.redundant` and
  prints the counted events on failure. Until the lead applies the budget, it is
  informational. `cargo xtask perf check-budgets` stays green either way, because the
  manifest and budgets change together.
- **Scenarios with a deliberate restart:** a future scenario that tests a user-requested
  restart needs its own allowance. The table row is the place, so no scenario-level flag
  exists yet.
