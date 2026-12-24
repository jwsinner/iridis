# 1371 — Debug test runs: a stepping test is held only while it waits

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AJ, under spec §13.0 · **Tickets:** hardening AJ (review of batch AG, finding 2) · **Amends:** ADR 1340 · **Related:** ADR 1313

## Context
ADR 1340 holds a test process whenever *another* process is paused or stepping from a
recent pause, so a test stepping over or into a `GenServer.call` waits as long as the
server is paused. It made no difference between a stepping test that waits on that server
and one that runs its own lines: with two or more processes holding the tests (the other
process paused, and the test's own fresh step), every test process that was not paused was
suspended, the stepping one included. The review of batch AG found that a test stepping
over an unrelated line (`b = a + 1`) while another process was paused stayed suspended in
6 of 8 runs and never reached its next line until the other process was continued.

A common flow: a `Task.async` fun stops at its own breakpoint, and the user steps the test.
The step silently does nothing.

## Research
- What a stepping test is doing, from `process_info/2` (no user code, no suspend):
  - just resumed for the step: `waiting` in `erts_internal:breakpoint/4` (the guard's resume
    has not reached it yet);
  - running its lines: `running` or `runnable`;
  - `Process.sleep/1`: `waiting` in `'Elixir.Process':sleep/1` (Elixir's own `receive
    after`, measured on 1.20.5) or `timer:sleep/1`;
  - a `GenServer.call`, `Task.await`, `assert_receive`: `waiting` in `gen:do_call/4` or the
    test's own function.
- Once suspended, a process reports `suspended`, but its message queue length and current
  function still answer (measured on OTP 29.2: two messages sent to a suspended process
  show as `message_queue_len` 2). So a held test whose wait a message may have ended can
  be seen.
- The reviewer's lab and the rules lab below show the race is deterministic once the
  stepping test is registered before the step: with main's agent every step was held.
- Other tools: IntelliJ's JVM debugger resumes every thread for a step by default (its
  "resume only the current thread" setting is off), so the stepping thread is never the
  one left suspended. Here another process stays paused while the test steps, so only the
  stepping test needs care.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A stepping test is held only while it waits (not in the breakpoint, not sleeping), looked at every 10 ms while it runs; held, it is let go when its message queue or function changed (chosen)** | One `process_info/2` per stepping test every 10 ms while it runs next to another stop, every 100 ms while it is held | Steps over the test's own lines and sleeps run; a step over a call to a paused server, or over `Task.await` on a paused task, waits as long as the pause; a step over a call to a running process goes on when the answer comes (at most 100 ms later) | Nothing to show | A process that waits on a running one is held until a message reaches it: its own timeout is frozen meanwhile, as for a test that is not stepping |
| B. Hold a stepping test only when the paused process is one its step follows or calls | No polling | Needs to know who a `receive` waits for: an `assert_receive` on a paused sender looks like any wait | — | Misses the sender case of ADR 1340 |
| C. Hold it once its step ran some time without reaching a line | One timer | A step over a 50 ms line is held after the delay, the same hang later | — | Timing-dependent |
| D. Never hold a stepping test (ADR 1313) | — | A step over a call to a paused server times out (ADR 1340's reason) | — | — |

## Decision
**A.**
- In `sync_hold/1` a stepping test, next to another process that holds the tests, is held
  when its status is `waiting` and its function is not `erts_internal:breakpoint/4`,
  `timer:sleep/1` or `'Elixir.Process':sleep/1`. The queue length and function when it was
  held are kept (`step_q`).
- While such a test runs, the hold is chosen again every ?STEP_POLL_MS (10 ms); while it is
  held, every ?STEP_HELD_POLL_MS (100 ms): a changed queue length or function lets it run,
  and it is looked at again. One timer (`hold_timer`, now `{Ref, At}`) serves this and
  ADR 1340's step hold, set to the earlier of the two.
- Tests that do not step are held as before (ADR 1313), and a step still never holds the
  stepping process for its own sake (ADR 1340).

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::a_test_stepping_while_another_process_is_paused_reaches_its_lines`
  (OTP 29.2, `+D`): a call is paused; a fake test process stopped at its own breakpoint
  steps over a match, a line that computes, and `Process.sleep(30)`, 20 rounds: every step
  reached its line within 3 s. **Main:** 60 of 60 steps stayed `suspended`.
- Gated `ide-debug/tests/test_run_elixir.rs::a_test_stepping_while_a_task_is_paused_runs_its_lines`
  (Phoenix fixture): a task stopped at its breakpoint; the test steps over
  `Process.sleep(50)` (60 ms) and a busy line (20 ms), then over `Task.await(task)` while
  the task stays paused 5.5 s, and passes. **Main:** "no stop at line 41 within 3s" (the
  first step).
- ADR 1340's three tests, and this one, each 20 times: see the batch AJ progress entry.

## Consequences
- `docs/debug-protocol.md` says when a stepping test is held.
- Known limitation, unchanged in kind: a stepping test held while it waits on a running
  process is let go when a message reaches it, not before; a wait that ends by its own
  timeout (a `receive … after` loop other than `Process.sleep`) is frozen while another
  process is paused.

## How to overrule
Make `step_wanted/2` return `{hold, …}` for every stepping test to go back to ADR 1340.
