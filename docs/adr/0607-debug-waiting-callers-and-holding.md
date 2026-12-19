# 0607 — Waiting callers against their timeout, and holding them

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0600, 0601, 0603

## Context
Pausing a GenServer makes every caller's `GenServer.call` count down to its 5 s default
timeout. After that, the callers crash, often the very request the user is debugging.
The user needs to see who is waiting and for how long, and optionally to stop the clock.

## Decision
- **Callers** are the processes in `gen:do_call/4` that monitor the paused server, found
  from `monitored_by` and `current_stacktrace`. The timeout comes from the `gen:do_call`
  frame's arguments when readable, otherwise 5,000 ms (`exact` says which).
- **Exact arrival.** While a server is paused, the watcher traces its `receive` with a
  match spec that passes only `$gen_call` messages. The time a call arrived is then known,
  and `remaining_ms` is exact for calls made after the pause. For calls made before it,
  `waited_ms` is a lower bound (the time since the pause). The request is shown for
  queued calls; the one being handled has none.
- **Holding** ("pause the callers too") suspends the callers with
  `erlang:suspend_process/1`. A suspended `gen:do_call` cannot time out. A reply that
  arrived meanwhile is still received on resume, because `receive ... after` checks the
  mailbox before its timeout.
  - Callers are resumed when their reply arrives after the server resumes, when the hold
    is turned off, 30 s after the server resumed at the latest, or when the watcher dies
    (the VM undoes a dead process's suspensions).
- **UI.** The Callers tab lists them soonest-to-time-out first, with a live countdown, a
  progress bar against the timeout, and Hold / Release. It refreshes once a second while
  shown.

## Alternatives
- **Patching the callers' timeouts.** Not possible: the timer is a `receive ... after`
  in their own frame.
- **`sys:suspend` of the server instead of a breakpoint pause.** Not relevant: the
  server is paused by the debugger, and its callers are the problem.
- **Polling the server's mailbox for calls.** Rejected: it gives no arrival time, so no
  exact remaining time.

## Consequences
- Measured in the gated test: the callers answer in 0.6–1.4 ms. Caller b waited
  453 ms (being handled, lower bound) and caller c 401 ms (queued, exact, request
  `{:add, "c"}`). Held callers outlived a 5.5 s pause, against a 5 s timeout, and got
  `:ok`.
- Holding stops other processes: the button says so, and it is off by default.
