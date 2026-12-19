# 0565 — Step acceptance fixture and the real `debug.step` measurement

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-04, under spec §13.0 · **Tickets:** DBG-04 · **Related:** ADRs 0494, 0535, 0560

## Context
DBG-04's acceptance is a fixture debug module whose expected stop sequences are a table in
a gated test. It must cover recursion, `case`/`with`/`cond`, a comprehension,
`try`/`rescue`, a GenServer call, an Agent fun, and two processes stepping at once.
`fixtures/` is protected (§3.6). ADR 0535 measured `debug.step` with a CONTINUE stand-in
until real steps existed.

The old test was also flaky under parallel load. It failed with "no redraw requested after
the change", then a poisoned-mutex follow-on. The worker publishes the snapshot and then
calls `notify`, so the test could read the new snapshot before the redraw timestamp was
recorded. It asserted while holding the lock, which poisoned it for the notify closure on
the worker thread.

## Decision
- **Fixture location.** The module is `crates/ide-debug/tests/support/stepping.ex`
  (`Shop.Stepping`, `Shop.Stepping.Counter` and `Shop.Stepping.Pipes`). The test copy of
  `fixtures/phoenix` gets it as `lib/shop/stepping.ex`. Lines are fixed: new code is
  appended. The lab script `session_lab.exs` gains `stepping_start` and
  `run [Mod.]scenario <literal>`, which run each scenario in a new process, and reports
  results.
- **Table.** `crates/ide-debug/tests/stepping_elixir.rs` `SCENARIOS` lists:
  - for each scenario: a breakpoint, then rows of (process, action, expected stops);
  - each expected stop is in Main or Other, with function and line, or the process exits,
    or the run finishes with its result.

  Two processes stepping `twice/1` at once, and run to an unbreakable line, are separate
  checks.
- **Shared support.** The phoenix helpers moved to `tests/support/phoenix.rs`, included
  with `#[path]` by both gated tests.
  - `Ui::notify_after` waits (bounded) for the redraw request instead of asserting at
    once.
  - Every lock is taken poison-safe.
- **`debug.step`.**
  - The session test now stops at `ProductController.index/2` line 7 and calls
    `step_over`. It measures from the call to the redraw request for the step's stop at
    line 9 (the first new stop of that process after the command), with 60 rounds after 5
    warm-up rounds.
  - Step into (7 → `Catalog.list_products/0`) and step out (back to line 9) are reported
    beside it.
  - p95 ≤ 15 ms is asserted in a release build.
  - This replaces ADR 0535's CONTINUE stand-in.

## Consequences
- Medians of three release runs at load 6–9 on 16 cores: `debug.step` p50 1.19 ms and p95
  1.73 ms (`docs/perf/dbg-04-stepping.md`). That leaves about 8× headroom.
- DBG-10's perf-e2e GUI scenario still replaces the gated test as the budget's source of
  record (ADR 0494).

## How to overrule
Move the stepping module into `fixtures/phoenix` (a protected-path change for the lead),
and drop the copy step.
