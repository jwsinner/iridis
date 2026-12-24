# 1341 — The debug agent suspends test processes only outside a message's `try`

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AG, under spec §13.0 · **Tickets:** hardening AG (review of batch AD, finding 2) · **Amends:** ADRs 1312, 1313

## Context
The agent handles each message under `try`; when it raises, it goes on with the state from
*before* the message (ADR 0520, ADR 1312). ADR 1313's tick handler called `sync_hold/1`,
which suspends test processes, and then went on to the compiler tracer check, the reload
sync and the BEAM-only raise sync. If one of those raised after `sync_hold/1` had suspended
a process, the state that listed it in `held` was dropped. The next tick suspended it
again. Suspends count in the VM, and resume and detach resume each held process once, so
the test stayed suspended until the agent exited: a debug test run that hangs after the
user continues.

## Research
- `erlang:suspend_process/2` increments a per-suspender count; `resume_process/1`
  decrements it. The VM drops a process's suspends when the suspender exits.
- Reproduced with a test-only fault point after the hold work (below): after 2.5 s of
  raising ticks and a good one, the fake test process was still `suspended` after the
  paused process continued, and `waiting` only once the agent exited.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The tick only marks a re-sync due (`held_for = resync`); `hold_tests/1` in `loop/1`, after `handle/2` and outside its `try`, suspends (chosen)** | Same work, one message later | No lost suspend | — | A tick that raises later loses only the mark: the next good tick re-holds |
| B. Run `sync_hold/1` last in the tick | Same | Fixed today; the next thing added after it reopens it | — | Fragile |
| C. Undo the tick's suspends in `handle/2`'s catch | Needs the tick's partial state | — | — | The catch has only the old state |

## Decision
**A.** `resync_hold/1` sets `held_for` to `resync` (nothing to do when nothing is paused,
stepping or held). `hold_tests/1` runs after every message in `loop/1`, outside the `try`,
and re-chooses when the counts changed or a re-sync is due. The step-hold timer of ADR 1340
uses the same mark. The test-only fault hook gets the point `tick_after_hold`, after the
tick's hold work.

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::a_tick_that_raised_after_holding_a_test_leaves_it_resumable`
  (OTP 29.2, `+D`). The rules lab creates ExUnit's table and adds a fake test process while
  a call is paused; the tick raises at `tick_after_hold` for 2.5 s. After the fault is off
  the process is held (`suspended`); when the call continues it is `waiting` again.
  **Main with the hook only:** still `suspended` after the continue (`waiting` only after
  the agent exited).

## Consequences
None for users when nothing raises.

## How to overrule
Call `sync_hold/1` in the tick again; keep the hook point.
