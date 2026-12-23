# 0985 — Debug test: `assert_receive`'s default wait goes up to 5 minutes; written timeouts and `refute_receive` stay

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** hardening batch C agent, under spec §13.0 · **Tickets:** DBG-08 (hardening) · **Related:** ADRs 0607, 0611, 0612

## Context
DBG-08's "Not done": a test paused at a breakpoint fails its `assert_receive` or
`refute_receive` timeout when the user resumes. The common case is a test that sends to
another process and waits with `assert_receive`, while that process is paused at a
breakpoint: the test is not paused itself, so its 100 ms wait runs out while the user
looks at the paused process. The fix must not change user code.

## Research
Read from Elixir 1.18.4, 1.19.7 and 1.20.5's ExUnit (the same in all three):

- **The test's own timeout.** `ExUnit.Runner.get_timeout/2` returns `:infinity` when
  `trace: true`, whatever the tags say. Debug runs already pass `--trace` (ADR 0612). So
  `ExUnit.configure(timeout: :infinity)` adds nothing, and `@tag timeout:` cannot bring the
  timeout back.
- **`assert_receive`'s wait.** `assert_receive/3` expands to a `receive … after timeout`.
  The timeout is read when the assertion runs, through
  `ExUnit.Assertions.__timeout__(nil, :assert_receive_timeout)`, which is
  `Application.fetch_env!(:ex_unit, :assert_receive_timeout)`. A configured value set
  before the test runs therefore applies.
  - `__timeout__/2` accepts only a non-negative integer. `:infinity` raises
    `ArgumentError` in every assertion, so the largest usable value is a large integer.
  - A timeout written in the test (`assert_receive msg, 500`) is a literal in the
    compiled code. Nothing outside the code can change it.
- **`refute_receive`'s wait** is the passing case: it waits the whole timeout whenever no
  message comes. Raising it would make every passing `refute_receive` that long.
- **The BEAM.** A `receive … after T` timer starts when the receive is entered, and no
  other process can extend it. Suspending the waiting process does hold it, though.
  Measured on OTP 29.2 with `erlang:suspend_process/1`: a process in
  `receive … after 100` was suspended for 300 ms and then resumed. A message sent before
  the resume, or up to 50 ms after it, was received; one sent 200 ms after the resume
  timed out. So the timer does not run out while the process is suspended.
  - The catch is knowing which processes are the test's. ExUnit gives the formatter no
    pid. Suspending the wrong process (a sandbox owner, a process the paused one calls)
    can deadlock the run.
  - That makes it new engine behaviour for DBG-08's follow-up, not a hardening fix (see
    Consequences).
- **Other tools.**
  - JUnit 5 has `junit.jupiter.execution.timeout.mode = disabled_on_debug`: timeouts are
    off when a debugger is attached.
  - ElixirLS' documentation and forum answers only advise `--trace` for debugging tests.
    They do nothing about `assert_receive`.
  - OTP's `debugger` does nothing either.
- **Other timeouts in the code under test** (`GenServer.call`'s 5 s, `Task.await`) are
  the app's own. A call into a paused process times out as it would in production; DBG-07's
  held callers (ADR 0607) are the tool for those.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Debug runs raise `assert_receive_timeout` to 5 min (only upwards), set in the formatter's `init` after `test_helper.exs`** | None | A pause of up to 5 min in the sending process no longer fails the test; a message that never comes fails after 5 min instead of 100 ms | — | A user debugging a missing message waits for the failure (or stops the run) |
| B. The largest integer (~49 days), as JUnit's `disabled_on_debug` | None | No pause ever fails it | — | A missing message never fails the test: the run hangs until Stop |
| C. Also raise `refute_receive_timeout` | Every passing `refute_receive` waits that long | Debug runs of suites with `refute_receive` crawl | — | — |
| D. Rewrite `receive … after` in instrumented test modules to discount paused time | A loop per receive | Exact | — | New instrumentation in a hardening window; only modules with breakpoints are instrumented |
| F. While any process is paused, the engine suspends the test's process (its timer then waits) | Two BIF calls per pause | Exact for the test process, written timeouts included | — | Needs the test pid, which ExUnit does not hand out; a wrong guess can deadlock; new engine behaviour |
| E. Leave it | — | The DBG-08 failure stays | — | — |

## Decision
- **A**, in `Iridis.ExUnit.Debug.await/0`, which runs in the formatter's `init` once
  `test_helper.exs` has configured ExUnit.
  - If `assert_receive_timeout` is an integer below 300,000 ms, it becomes 300,000 ms.
  - A larger value configured by the user is kept.
  - Plain runs are unchanged.
- **Not changed, and documented** (release notes, known limitations, DBG-08 README):
  - a timeout written in the test;
  - `refute_receive`;
  - the app's own timeouts (`GenServer.call`, `Task.await`);
  - a pause longer than 5 minutes.
- **Gated test:** `test_run_elixir::assert_receive_waits_while_the_sender_is_paused`. A
  test spawns a process that sends to it; that process stops at a breakpoint. The test
  waits in `assert_receive` for 1.5 s before the resume, then passes. Without this change
  the same run fails with ExUnit's "Assertion failed, no matching message after 100ms".

## Consequences
- In a debug run, a test whose message never comes fails after 5 minutes. The run's
  output and the Debug view show the test process waiting in `receive`.
- F is the way to also cover written timeouts. It needs the test process's pid, for
  example from the runner's spawn, which a follow-up ticket can take up with the
  measurement above.

## How to overrule
Pick B: change `@receive_ms` in `formatter/lib/iridis/ex_unit/debug.ex` to `4_294_967_295`.
