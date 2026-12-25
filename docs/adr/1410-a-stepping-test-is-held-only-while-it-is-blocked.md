# 1410 — Debug test runs: a stepping test is held only while it is blocked; the suspend is checked, and a stray message costs it microseconds

**Status:** accepted
**Date:** 2026-12-25 · **Decided by:** implementing agent for hardening batch AN, under spec §13.0 · **Tickets:** hardening AN (review of batch AJ, findings 1 and 4) · **Amends:** ADRs 1340, 1371 · **Related:** ADRs 1313, 1370, 1411, 1412

## Context
While another process is paused in a debug test run, the agent suspends the test's
processes so their `receive … after` timers do not run (ADR 1313). A *stepping* test is the
hard case, and each of the last three rounds broke it a new way:

- AG (ADR 1340) held it always, so its own lines never ran.
- AJ (ADR 1371) held it while it "waits" and let it go when its message queue length or
  function changed. It looked every 10 ms while the test ran and every 100 ms while it was
  held.
- The review of AJ found that **any** message let it go, even one its `receive` ignores. It
  then ran until the next look, about 10 ms, and its timer ran all that time. A test
  stepping over `receive {reply, V} -> V after 2000 -> timeout end`, with the server it
  waits on paused and a stray message every 20 ms, was free in 11 % of 1 ms samples. It
  timed out after 18 s while the server was still paused. In real code this is a 5 s
  `GenServer.call` that times out after about 50 s, because the test also gets PubSub,
  telemetry or `:timer.send_interval` messages.
- The review also named a plausible race (finding 4). A test is seen waiting, but its reply
  lands before the asynchronous suspend takes effect. It is then suspended with the same
  function and queue length, so it looks like it still waits.

So this ADR states the rule first and then picks a mechanism that keeps it. No more
heuristics stacked on each other.

## The invariant
While some *other* process holds the tests (it is paused, or it is stepping from a pause
that started less than 2 s ago):

1. **A stepping test is suspended only while it is blocked in a `receive`.** That is
   status `waiting`, not at the breakpoint it was resumed from
   (`erts_internal:breakpoint/4`), and not in a sleep (`timer:sleep/1`,
   `'Elixir.Process':sleep/1`). It is never suspended while it runs its own code or
   sleeps. So its `receive … after` timer runs only while it runs.
2. **A held stepping test is let go as soon as a message reaches it.** The agent cannot know
   whether its `receive` matches the message, so the test itself must look.
3. **If it blocks again without having taken a message,** it is still in the same wait, and
   it is suspended again at once.

## Research (OTP 29.2, measured)
- **Trace events and suspended processes.** On a waiting process with `running` and
  `'receive'` set in a trace session, `T ! stray` sent while T was suspended gave no event.
  The `'receive'` event came only when T next handled its signals: at `resume_process`, or
  when a `process_info` asked for its queue. So no trace flag says that a message reached a
  suspended process, and a look is the only way to know. `'receive'` tracing is therefore
  no help with rule 2. It would also copy every message the test gets into the agent.
- **Scheduling events.** With `running`, a waiting process that gets a message gives `in`,
  then `out` once it blocks again. The stray reached the `out` event in 2–12 µs on an idle
  VM. An `out` event followed by a check that it was blocked, a suspend, and a check after
  the suspend took 3–25 µs (p50 3 µs). With 16 or 32 busy processes on 16 schedulers it
  took 33–50 µs. But `running` on a busy process gave **32,599 events in 1 s**. Tracing
  a stepping test all the time is too costly. It is turned on only from the moment the test
  is let go until it blocks again (or until the next look).
- **Two traps found while building it.**
  - Asking a traced process for its queue length schedules it so it can answer, and that
    is another `in`/`out` pair. Answering each `out` with such a question gave **8,298
    events in 20 ms**. So the watch turns the trace off before it asks anything.
  - A `process_info/2` with several items, the queue length among them, is answered by the
    process itself. Its `status` then reads `running` while it is busy answering signals.
    - With another process asking a blocked process for those four items in a loop
      (156,723 times in 300 ms), 22 of 100 such reads said `running`. For `status` asked
      alone, 99 of 100 said `waiting` and 1 `runnable`.
    - In one lab run it read `running` for the whole 4 s, so a blocked test was never seen
      blocked and timed out.
    - Asked alone, `status` is read from the process's state and leaves its reductions
      alone: a tight loop of such reads held them at 6.

    So `blocked/1` asks for the status alone first, then the rest.
- **Trace sessions do not interfere.** A process traced for `call` by one session and for
  `running` by another gets both kinds of event, each sent to its own tracer. Turning one
  session's flag off left the other's on. The agent's other tracing (call history, raises,
  calls, the mailbox watcher, ADRs 0761, 0642) each has a session of its own. Breakpoints
  and steps use `erl_debugger` and instrumented code, not tracing.
- **Ordered signals close finding 4.** `suspend_process(T, [asynchronous])` and a
  `process_info/2` that follows it are signals from one process to another, and they arrive
  in order. Measured, the answer always showed `status` `suspended`. So that answer
  describes T *after* the suspend took effect. The hold checks that answer: T must be in
  the same function, with the same queue length, and with no more reductions than the
  suspend and the look cost (a multi-item `process_info` costs the target one reduction,
  and so does a suspend; `?LOOK_REDS` = 2). If the check fails, T ran or got a message
  between the look and the suspend, and it is let go at once. Waking for one ignored
  message costs 6 reductions; a call round trip costs about 11.
- **Grace before the first hold.** If a test is held the moment it blocks, every short
  call to a process that is not paused is held too. It then waits for the next look, so a
  step over many short calls becomes slow. AJ had this, worse (up to 100 ms per call). A
  test is held only when two looks in a row saw it blocked in the same place without
  having run. Calls answered within one look are never held. A wait on a paused process
  costs its timer up to two looks, 5–10 ms.
- **Other tools.** JVM debuggers (IntelliJ, VS Code) resume the stepping thread and, with
  "suspend all", every other thread, and suspend them all again at the next stop. They do
  not try to freeze one thread's timeouts while it waits on another. Erlang's debugger is
  non-stop, so only the test's processes are held here.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Looks every 5 ms at the stepping test alone: held after two looks found it blocked without having run, with a check after the suspend; let go when a look finds its queue grew; watched by a `running` trace session from then until it blocks; held again at once if it took nothing (chosen)** | One `process_info/2` per stepping test every 5 ms, only while another process holds the tests; a let-go costs about two trace events and two `trace:process` calls | Waits on a paused process last as long as the pause; a stray message costs the timer tens of µs (measured: 9–35 ms free in 4 s with a stray every 20 ms, about one stretch per stray, most under 0.3 ms); a reply from a running process is seen within 5 ms | — | A test blocked in a `receive … after` loop that is not a sleep is frozen while another process is paused, as before (ADR 1371) |
| B. Trace the stepping test (`running`, `'receive'`) for as long as it steps | 32,599 events/s for a busy step; every message copied to the agent | — | — | Still needs looks: there are no events while it is suspended |
| C. Polling only, re-holding within ~1 ms of a let-go when it is back in the same function | A look per ms per stepping test | A stray costs up to 1 ms (5 % of the time with a stray every 20 ms) | — | Tuned, not exact |
| D. Hold until it leaves the waiting function | No polling while held | A reply from a running process is never seen: the test waits until the other process continues | — | Hangs a step over a call to a running server |
| E. Trace `send` on every process, matching messages to a held test | A match spec run on every send in the VM; setting and clearing the flag touches every process | Let go the moment a message is sent | — | Cost paid by the whole VM, and by everyone's code |
| F. Keep AJ's rule (ADR 1371) | Same looks plus a full re-choice each time | Stray messages time the test out (finding 1) | — | Finding 4 |

## Decision
**A.**
- Next to another holder, each stepping test has a state, kept in the hold's own record
  (ADR 1412):
  - `{look, Seen}`: it runs, or was seen blocked once.
  - `{held, Q, R}`: it is suspended in a wait.
  - `{watch, Q}`: it was let go because its queue grew to `Q`.
- One timer (`hold`) fires every `?STEP_LOOK_MS` (5 ms) while any stepping test has a
  state. It also fires when a step's 2 s hold runs out (ADR 1340).
- **`look`.** Blocked at two looks in a row, in the same function, with the same queue
  length, and with at most `?LOOK_REDS` reductions between the looks: it is suspended, then
  checked (`try_hold/4`).
- **`held`.** Its queue grew: it is let go (`let_go/2`). A `running` trace in the session
  `iridis_dbg_hold` is turned on before the resume.
- **`watch`.** At its next `out` event, or at the next look, whichever comes first, the
  trace is turned off and then:
  - blocked with a queue at least `Q` long (it took nothing): it is held again at once,
    checked;
  - blocked after it took a message: `{look, Seen}` (a new wait);
  - not blocked at an event (preempted, or busy answering signals): watched again;
  - not blocked at the look: `{look, none}`.
- The trace session is made when first needed and destroyed at detach. Tests that do not
  step are held as before (ADR 1313).
- **Finding 4** is closed by the check after the suspend. A test that got its reply, or
  ran, between the look and the suspend is let go at once. No 1 µs window is left in which
  a running test stays held.

## Tests
Gated, OTP 29.2, release:
- `ide-runtime/tests/debug_rules_elixir.rs::a_stepping_test_waiting_next_to_a_pause_lets_stray_messages_pass`
  (rules lab, `+D`). A call is paused. A fake test steps over
  `receive do {:reply, v} -> v after 500 -> :timeout end` while a process sends it
  `:stray` every 20 ms. A tight loop times every stretch in which it is not suspended.
  - Now, 20 of 20 at load 13–54: it did not time out in 9 s. It was free 9–35 ms in all
    over 4 s, in about 190 stretches (one per stray), most under 0.3 ms; the longest in a
    run, 0.1–18 ms, comes when a stray lands while the agent is busy or descheduled.
    `{:reply, 7}` ended the step in 10–20 ms, with the other process still paused. The
    agent spent about 26 k reductions in 2 s on it.
  - **Main:** the receive timed out about 4 s in (held in 93 of 4,000 samples once the
    tight loop ran; 1,806 of 2,000 with 1 ms samples alone, then the time-out at 4.7 s).
- `ide-debug/tests/test_run_elixir.rs::a_test_stepping_over_a_call_waits_while_other_messages_arrive`
  (Phoenix fixture). The test starts `:timer.send_interval(20, :tick)` and steps over
  `GenServer.call(Shop.Stepping.Counter, {:add, 3}, 200)`. The server stops at its own
  breakpoint for 5 s.
  - Now: the test passes in 5.06 s.
  - **Main:** `** (exit) exited in: GenServer.call(Shop.Stepping.Counter, {:add, 3}, 200)
    ** (EXIT) time out` after 2.1 s, with the server still paused.
- `debug_rules_elixir.rs::a_stepping_test_calling_a_running_process_is_let_go_at_each_answer`
  (finding 4's shape, and the cost of holding). A call is paused. The test steps over 100
  calls to a process that is *not* paused and answers each after 3–12 ms, so it is
  suspended around the time each answer lands.
  - Now: the step took 0.85–1.11 s in 20 of 20 rounds (twice 20). The calls themselves take about
    0.85 s.
  - **Main:** 4.96–5.75 s, each held call waiting for the 100 ms look. None got stuck in
    2,000 calls, so the race of finding 4 did not reproduce. This test fails on main through
    its 3 s bound.
- Kept: ADR 1340's three tests, ADR 1371's two, and ADR 1370's two (see the batch AN
  progress entry for the 20-run repeats).

## Consequences
- `docs/debug-protocol.md` says when a stepping test is held.
- Known limitation, unchanged in kind: a stepping test blocked on a process that is not
  paused is held after two looks and let go within a look of its answer. A stepping test
  that blocks in a `receive … after` loop other than a sleep has its timer frozen while
  another process is paused.

## How to overrule
Set `?STEP_LOOK_MS` higher for fewer looks, at the cost of reply latency. To go back to
holding a stepping test from the first look, make `step_look/2` call `try_hold/4` for any
blocked result.
