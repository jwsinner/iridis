# 1340 — Debug test runs: a stepping test is held while another process is paused, and a step holds the tests for up to 2 s

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AG, under spec §13.0 · **Tickets:** hardening AG (review of batch AD, finding 1) · **Amends:** ADR 1313 · **Related:** ADRs 0560, 0561, 0985

## Context
ADR 1313 suspends a debug test run's test processes while some process is paused, so their
`receive … after` timers stand still. It left out every *stepping* process: "a step that
never reaches a line would otherwise hold the test for good". That made the main debugging
flow of a test fail:

- The test is stopped at `GenServer.call(server, msg, 1000)`. The user steps into it (the
  step follows into the server, ADR 0561, and stops there) or over it (the server has a
  breakpoint of its own). The server is now paused, but the test is in the agent's
  `steps`, so it was not held. Its call timed out after 1 s while the user looked at the
  server.
- The same for stepping over `assert_receive` while the sender is paused. Since ADR 1313
  the default wait in a debug run is ExUnit's 100 ms again (before, 5 minutes), so this
  failed where it used to pass.

A second case was by design in ADR 1313. The sender is paused, and the test waits in
`assert_receive`. When the user steps the sender, the sender is no longer paused while the
step runs, so every test is released for that time. On OTP 29 a suspended process's timer
keeps its remaining time (measured below), so each step costs the test the step's run time.
A step over a slow line, or a few steps in a row, ran a 100 ms wait out.

## Research
- **Timers while suspended.** A process in `receive … after 1000` is suspended from
  200 ms to 1700 ms. On OTP 29.2 it times out at 2502 ms: the timer keeps its remaining
  time. On OTP 27.3 it times out at 1703 ms, at the resume. The debugger needs OTP 29.
- **Who can be held safely.** A paused process runs nothing, so holding any other test
  process while it is paused costs nothing it could need. A stepping process must run to
  reach its next line, so it must never be held for its *own* step. When it waits on
  another process that is paused (a call, a `receive`), holding it changes nothing it
  could do, and stops its timer.
- **A step in flight.** A step usually reaches its next line within milliseconds. A step
  over a slow call, or one that never reaches a line (the process returns into OTP code
  and waits), runs on. While it runs, the stepping process may need a test process (a
  `GenServer.call` *to* a test process is rare, sends are not affected). Holding the tests
  for a bounded time keeps short steps free, and a step that runs longer releases them.
- **Other tools.** IntelliJ's and VS Code's JVM debuggers default to "suspend all threads"
  on a breakpoint and resume all threads for a step, with a "suspend thread" option per
  breakpoint. JUnit 5 can turn its timeouts off under a debugger
  (`junit.jupiter.execution.timeout.mode=disabled_on_debug`, ADR 0985's option B).
  Erlang is non-stop, so only the test's processes are held here.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Hold every test process but the paused ones whenever some *other* process is paused or stepping from a pause less than 2 s ago (chosen)** | One more `map_size` key per agent message; an ETS select when the counts change; one timer when only steps hold | Stepping into or over a call in a test works with any timeout; stepping the sender costs the test nothing for steps under 2 s | Nothing to show | A stepping process that needs a test process waits up to 2 s |
| B. Hold stepping tests only while another process is paused | Same | Fixes the call case; stepping the sender still runs the wait out | — | — |
| C. Raise the 5-minute default again when a step is the only stop | — | Written timeouts and `GenServer.call` still fail; a failing `assert_receive` looks hung again (ADR 1313's reason) | — | — |
| D. Hold for the whole step, without a bound | Same | Exact for slow steps | — | A step that never reaches a line holds the tests for good (ADR 1313's reason) |

## Decision
**A.**
- The steps the agent starts (`start_step/3`) carry `hold_until`, 2 s after the start
  (`?STEP_HOLD_MS`).
- The processes that hold the tests are the paused ones and those whose step's
  `hold_until` has not passed. A test process is held when one of them is *another*
  process; paused ones are never suspended. So a test stepping into or over a call waits
  as long as the server is paused, and a test stepping alone holds nothing of its own.
- With nothing paused and only steps holding, a timer re-chooses when the first hold runs
  out, so a step that runs longer releases the tests then, not at the next tick.
- The 5-minute default stays the fallback for an ExUnit without the table (ADR 0985).

## Tests
Gated, `ide-debug/tests/test_run_elixir.rs`, Phoenix fixture, OTP 29.2, the test file
`tests/support/step_call_test.exs` copied in:
- `a_test_stepping_into_a_genserver_call_waits_while_the_server_is_paused`: stop at
  `GenServer.call(Shop.Stepping.Counter, {:add, 1}, 1000)`, step into, the server stops in
  `handle_call/3`, 2.5 s later it is resumed; the test stops at its next line and passes.
  **Main:** `** (exit) exited in: GenServer.call(Shop.Stepping.Counter, {:add, 1}, 1000)`,
  a timeout, and no stop after the call.
- `a_test_stepping_over_a_genserver_call_waits_while_the_server_is_paused`: the same with
  step over and a breakpoint in the server. **Main:** the same timeout.
- `a_step_in_the_sender_keeps_the_test_held`: the sender is paused at
  `Process.sleep(300)` while the test waits in `assert_receive` (100 ms); stepping over that
  line, then continuing, passes. **Main:** "Assertion failed, no matching message after
  100ms", and the run ended before the step did.
- ADR 1313's three tests still pass.

## Consequences
- Known limitation: a step that runs longer than 2 s (a step over a slow call) releases the
  tests while it runs; a test waiting on that process then spends its own wait.
- `docs/debug-protocol.md` says who holds the tests.
- Residual risk, not verified: a test process suspended while it loads a module on demand
  (`code:ensure_loaded/1` from an undefined-function call) could keep the code server
  waiting on it, and with it an instrument or restore the agent asks for. The suspends are
  asynchronous, so the agent itself never waits on the test process. ADR 1313 has the
  same exposure for paused-only holds; nothing reproduced it.

## How to overrule
Set `?STEP_HOLD_MS` to 0 for option B, or remove the `[Only]` clause of `sync_hold/1` and
the `hold_until` of steps to go back to ADR 1313.
