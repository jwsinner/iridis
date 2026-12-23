# 0980 — Debug test: breakpoints that arrive before the formatter's boot are kept; the gated suite fails fast and says why

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** hardening batch C agent, under spec §13.0 · **Tickets:** DBG-08 (hardening) · **Related:** ADRs 0610, 0611, 0612, 0914, 0915

## Context
`crates/ide-debug/tests/test_run_elixir.rs` failed about 1 run in 6, on main before
DBG-09 and after it, at load 2–14 and at about 40. The test body's breakpoint stayed
`Resolved { status: Unverified, reason: "not_loaded" }`. A failing run took 110–200 s
instead of about 25 s, and the rest of the suite sometimes failed after it with
`Lost(PeerClosed)`.

## Research
- **Reproduced first, then traced.** Four runs of the suite on this branch's base failed
  twice (load 3–14). A trace written by the helper (a temporary `hc_log` to a file,
  removed again) made the failure go away for 30 runs: it shifted timing. So the trace
  also had to record the order of arrival.
- **Where the timing comes from.** A debug run's `ERL_AFLAGS` start the VM with
  `-s iridis_helper start … -s Elixir.Iridis.ExUnit.Boot start`. `-s` hooks run in order.
  - The helper's hook connects to the IDE at once.
  - The IDE binds the test-run session as soon as it accepts. It sends DEBUG_INFO, one
    BREAKPOINT_SET_PENDING per breakpoint, then TEST_READY (ADR 0611).
  - Only the next hook, the formatter's boot, starts `iridis_dbg_capture`, which owns the
    table the pending breakpoints and the `ready` flag live in. Before that, it connects
    the formatter's own channel and loads four modules.
- **What the engine did with an early request.** `add_pending/3` and `ready/0` saw no table
  and returned `pending` and `false`: the entry was dropped and the host was answered
  with the pending view (`not_loaded`), which is exactly the state seen in the failures.
  Then:
  - the barrier waited 60 s for a TEST_READY it had been sent already, printed "the
    debugger did not attach", and let the test run;
  - a test-body breakpoint whose SET_PENDING came before the table never armed;
  - the controller's, if it came just after the table, armed at the barrier. The test
    then stopped at line 7 and held its VM, while the test waited 90 s for line 5. That is
    the 110–200 s, and the VM still held explains the next test's `Lost(PeerClosed)`.
- **Deterministic reproduction.** A 500 ms sleep put (temporarily) at the start of
  `Iridis.ExUnit.Debug.boot/0` widened the window. Without the fix the run failed every
  time, in 174 s: no `add_pending` in the trace, `await done {timeout, #{ready => false}}`,
  and `arm … keys []` at the test module's `on_module`. With the fix, the same sleep
  passed all three tests in 28 s.
- **Ruled out.** Neither DBG-09's compiler tracer (`iridis_dbg_capture:trace/2`, ADRs 0914
  and 0915) nor its unchanged-bytes skip is involved: in every traced run the test
  module's `on_module` armed its pending entry before the reload tracer was installed. The
  `on_load` arming of raise notices (ADR 0651) concerns the recorder, not breakpoints.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `add_pending/3` and `ready/0` create the table if it is not there yet (`ensure/0`)** | One `ets:whereis` per call, as before | Breakpoints and TEST_READY are never lost, whatever the order of the hooks | — | A host that sent SET_PENDING to a VM that is not a test run would create a table nobody reads (no host does: the model sends it only in test-run mode) |
| B. Swap the `-s` hooks (the formatter's boot first) | — | Fixes this order only; the helper's channel could still be up first in another launch path | — | Changes the boot order every test run relies on (ADR 0092) |
| C. The host waits for a "capture ready" signal before sending | A round trip more per run | — | — | New protocol for a local ordering problem |
| D. Retry SET_PENDING on a timer | Polling | A test can run before the retry | — | The race stays |

## Decision
- **A.** `iridis_dbg_capture:ensure/0` returns whether the table exists, creating it first
  (`start/0`, idempotent) if not. `add_pending/3` and `ready/0` use it. `start/0` already
  tolerated a second caller, so the formatter's boot later finds it running.
- **The gated suite fails fast and says why.** `paused_at` (which replaces
  `paused_at_within`) watches the run as it waits for a stop. It fails at once if any of
  these happens first:
  - a process stops at another line (that line's breakpoint was not armed);
  - the link is lost;
  - the run ends;
  - the barrier prints its `Iridis:` line.

  Before it panics it cancels the run and waits for it to end, so no VM is left behind for
  the next test. The message gives the reason, the time, the load, the breakpoints, the
  paused lines and the run's last 40 lines of output. With the race forced, each test now
  failed on its own in 61 s ("the barrier gave up (Iridis: the debugger did not attach
  within 60 s …)"), and the later tests no longer failed because of the first.
- **No wire change.** No new method, event or capability bit.

## Consequences
- Acceptance: 22 of 22 consecutive runs of the whole `test_run_elixir` suite (its four
  tests, the new `assert_receive` one included) passed. The release build was run with no
  trace, at a 1-minute load of 14.9–36.1 when each run started, on 16 threads shared with
  other agents' builds. Each run took 27–90 s; the slow ones match the host's load (the
  plain `mix test` p50 went from 0.6 s to 1.5 s in them). Before the fix, main's code
  failed 2 of 4 runs at load 3–14.
- The barrier's "the debugger did not attach" is now true when it is printed: TEST_READY
  can no longer be dropped.

## How to overrule
Pick B: reorder the hooks in `ide_exunit::debug` (`ERL_AFLAGS`), and `ensure/0` can go back
to `table/0`.
