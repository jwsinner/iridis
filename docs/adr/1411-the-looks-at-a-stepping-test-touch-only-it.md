# 1411 — Debug test runs: the looks at a stepping test touch only that test; the held tests are a map

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AN, under spec §13.0 · **Tickets:** hardening AN (review of batch AJ, finding 3) · **Amends:** ADR 1371 · **Related:** ADRs 1313, 1410

## Context
ADR 1371 looked at a stepping test next to another stop every 10 ms while it ran and every
100 ms while it was held. Each look ran the whole hold sync:

- an ETS select over ExUnit's table of test processes;
- `lists:member/2` checks of every test against the held list and the wanted list, which
  is quadratic in the number of tests.

The review of batch AJ measured the agent's reductions in 3 s, with a call paused and a
test stepping over `timer:sleep(6000)`:

| Tests in the table | Reductions | Share of a core |
|---|---|---|
| 64 | 0.40 M | about 0.4 % |
| 500 | 8.7 M | 5 % |
| 2,000 | 59 M | 51 % |

With the test held in its step and 500 tests, it was 1.08 M, 11× the baseline. In practice
ExUnit's table holds only the running tests (about 2× the schedulers), but a big
`async: true` suite under `--trace` registers more.

## Research
- With ADR 1410 a look is about one process: `process_info/2` of that stepping test (its
  status, function, queue length and reductions while it runs; its queue length while it is
  held). It needs neither the table nor the other tests.
- The held set is consulted per test in the sync. As a map, `is_map_key/2` makes the sync
  linear in the number of tests.
- The full sync still runs when it can change something: when the number of paused or
  stepping processes changes, once a tick (1 s) while something is paused or held (a test
  that started meanwhile is held), when a step's 2 s hold runs out, and after held tests
  were let go for a load (ADR 1370).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A look touches only the stepping tests; the full sync runs only on a change and once a tick; the held set and the wanted set are maps (chosen)** | Measured (below): stepping over a sleep with 500 held tests, 61 k reductions per 3 s (main 8.69 M); held in its step, 47–57 k (main 1.02 M); no step, 33 k (main 95 k) | Same | — | None known |
| B. Keep the full sync per look, with maps | Linear: an ETS select of every test every 5 ms | Same | — | Grows with the suite |
| C. Cache the test table between ticks | Saves the select | Same | — | A stale cache misses a test that started |

## Decision
**A.**
- `hold_timeout/1` runs `step_look/2` for each stepping test only.
- `sync_hold/1` works on maps (`Want`, `Stepping`, `Keep`, and the held set). It runs from
  `hold_tests/1` when the paused or stepping counts changed, or when a re-sync is due.
- The `{look, …}`, `{held, …}` and `{watch, …}` states of ADR 1410 replace AJ's `step_q`.

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::a_stepping_test_costs_the_agent_little_next_to_many_held_tests`
  (rules lab, OTP 29.2, `+D`). A call is paused and 500 fake tests sit in ExUnit's table,
  all held. The agent's reductions in 3 s are measured three times:
  - with no step;
  - with a test stepping over `:timer.sleep(6000)` (it runs);
  - with a test stepping over a `receive` (it is held).

  The test asserts each stepping figure is under twice the no-step one plus 200 k.

  | | No step | Stepping over the sleep | Held in its step |
  |---|---|---|---|
  | **Main** | 95,208 | 8,694,795 (fails) | 1,018,956 |
  | Now | 32,957 | 60,793–60,930 | 47,255–57,148 |

  `IRIDIS_FAKE_TESTS` sets the count. For 64 and 2,000 tests, see the batch AN progress
  entry.

## Consequences
None for users. Stepping next to another stop now costs one `process_info/2` every 5 ms.

## How to overrule
Call `resync_hold/1` from `hold_timeout/1` to choose every hold again at each look.
