# 1313 — Debug test runs: the test's processes are suspended while a process is paused; `assert_receive`'s default wait stays as configured

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AD, under spec §13.0 · **Tickets:** hardening AD (review of the debugger and the test runner, finding 4) · **Amends:** ADR 0985 · **Related:** ADRs 0607, 0611, 0612

## Context
ADR 0985 raised `assert_receive`'s default wait to 5 minutes in debug test runs, so a test
waiting for a message from a process paused at a breakpoint would not fail at 100 ms. Debug
runs also pass `--trace`, which turns ExUnit's per-test timeout off (ADR 0612). Together
they made a *failing* `assert_receive`, often the very bug being debugged, wait 5 minutes
with nothing on screen. The run looked hung.

ADR 0985 named the better fix (its option F): while a process is paused, suspend the test's
process, so its timer stands still. It was left for later because "ExUnit gives the
formatter no pid" and suspending the wrong process could deadlock the run.

## Research
- **The test processes are known.** ExUnit's runner registers every test process, and
  every `setup_all` process, with `ExUnit.OnExitHandler.register(self())`. That inserts
  `{Pid, Supervisor, OnExits}` into the public ETS table named `ExUnit.Server`, which is
  removed when the test's `on_exit` callbacks run. This is the same in Elixir 1.18.4,
  1.19.7 and 1.20.5 (`runner.ex`, `on_exit_handler.ex`). The engine reads it with one
  `ets:select/2`. The table exists only while ExUnit runs, so a running app (DBG-09) has
  none.
- **Timers.** ADR 0985 measured on OTP 29.2 that a process suspended inside
  `receive … after 100` does not time out while it is suspended. A written timeout
  (`assert_receive msg, 200`), `refute_receive` and `GenServer.call`'s 5 s in the test
  process behave the same way.
- **Deadlock.** The only processes suspended are the test's and `setup_all`'s, never a
  paused or stepping one, and only while some process is paused. Anything the paused
  process needs from them waits anyway, because the paused process is not running. A
  stepping process is not counted as paused: a step that never reaches a line would
  otherwise hold the test for good. The VM undoes a process's suspends when it exits, so
  an agent that dies leaves no test suspended.
- **`erlang:suspend_process/2` with `asynchronous`** returns at once, so the agent never
  waits on a process in a long NIF. `resume_process/1` before the suspend takes effect
  cancels it.
- **Other tools.** JUnit's `disabled_on_debug` turns timeouts off entirely (ADR 0985's B).
  IntelliJ's and VS Code's JVM debuggers suspend all threads by default ("all-stop"),
  which has the same effect for the test thread. Erlang's debugger is non-stop, so here
  only the test's processes are held.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The agent suspends the test's processes while any process is paused; the default wait is no longer raised (chosen)** | One `map_size` pair per agent message; an ETS select and a few suspend/resume calls when the paused or stepping count changes, and once a second while paused | A failing `assert_receive` fails at its own wait (100 ms); waits on a paused process, written ones included, last as long as the pause | Nothing looks hung | Needs ExUnit's table; without it the 5 min default comes back (ADR 0985) |
| B. Raise the default only while a process is paused (the formatter asks the engine) | Same | The wait is read when `assert_receive` starts: a sender that pauses after that, the usual case, still fails at 100 ms | — | Unreliable |
| C. Keep 5 min, show "waiting for a message (debug run: up to 5 min)" in the UI | — | Still waits 5 minutes | A notice | Needs to know the test is in `assert_receive` |
| D. Rewrite `receive … after` in instrumented test modules | A loop per receive | Exact | — | New instrumentation; only instrumented modules |

## Decision
**A.**
- `iridis_dbg` keeps `held`, the test processes it suspended, and `held_for`, the paused
  and stepping counts they were chosen for.
  - After every message, if the counts changed, and on each tick while something is
    paused, it recomputes the set it wants. That set is every pid in `ExUnit.Server`'s
    table that is local, not paused and not stepping, and it is empty when nothing is
    paused.
  - It resumes the held processes it no longer wants, and suspends the new ones
    (`asynchronous`).
  - Detach resumes them all.
- `iridis_dbg:holds_tests/0` is true when the table exists. The formatter's `await/0`
  raises `assert_receive_timeout` to 5 minutes (ADR 0985) only when this is false.
- Not changed: `--trace` (ExUnit's runner process times the test and is not suspended, so
  its per-test timeout stays off, ADR 0612). Processes the test spawned are not held: a
  helper process's own `receive … after` still runs while another process is paused.

## Tests
Gated, `ide-debug/tests/test_run_elixir.rs`, on the Phoenix fixture with OTP 29.2:
- `a_written_timeout_waits_while_the_sender_is_paused`: `assert_receive :pong_late, 200`,
  with the sender paused for 1.5 s, passes. **Main:** "Assertion failed, no matching
  message after 200ms".
- `a_message_that_never_comes_fails_at_once_in_a_debug_run`: `assert_receive :never_sent`
  in a debug run fails with "no matching message after 100ms", 0.7 s after the run started.
  **Main:** it had not failed after 60 s (the wait was 5 minutes).
- `assert_receive_waits_while_the_sender_is_paused` (ADR 0985's test) still passes, now
  with the default 100 ms wait.

## Consequences
- ADR 0985's 5 minute default is now only the fallback for an ExUnit without the table.
- The release notes and known limitations say that written timeouts and `refute_receive`
  now wait while a process is paused, and that a failing `assert_receive` fails at its own
  wait.

## How to overrule
Make `iridis_dbg:holds_tests/0` return `false`: the formatter then raises the default
again, and nothing is held (`test_pids/0` should then return `[]` too).
