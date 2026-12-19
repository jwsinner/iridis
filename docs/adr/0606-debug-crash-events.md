# 0606 — Crash events from a logger handler, merged with the history

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0603, 0604, 0605

## Context
"Break on crash" for a process that is already dying cannot pause it: by the time the
VM knows, the stack is unwinding. The user needs the reason, the stack and what led to
it, shown at once and without cost while nothing crashes.

## Decision
- **A logger handler** (`iridis_dbg_crash`, level `error`) recognises the reports OTP
  and Elixir write when a process dies of an exception:
  - gen_server terminate (GenServer, Agent);
  - proc_lib crash;
  - Task terminating;
  - the VM's "Error in process".

  It passes a compact summary to the recorder. It runs in the logging process, costs
  nothing until an error is logged, and never raises (logger would remove it).
- **Project processes only**: the initial call, or a module on the crash stack, is
  project code (the step policy's root and packages).
- **Merged.** For a recorded process, the recorder's monitor also sees the exit. Both
  are merged for 100 ms into one CRASHED event with the reason, the Elixir-named
  exception (ADR 0604), the stack (file and line), the last message and the last 200
  history events.
- **UI.** The event becomes a notice. Clicking it selects the process's row, opens the
  crash report (Stack and Last Calls) in the History tab, and opens the source at the top
  project frame.

## Alternatives
- **Trace `exit` or `procs` for all processes.** Rejected: a message per process exit
  everywhere, and the reason without the stack.
- **Link or monitor every project process.** Rejected: unbounded monitors, and still no
  stack.
- **Pause at the crash.** Not possible after the fact. Break on raise (ADR 0602) pauses
  before the raise in instrumented modules.

## Consequences
- A crash the app's own logger filters out before handlers (a custom primary filter) is
  not seen.
- Measured in the gated test: a GenServer crash reaches the host in 149–158 ms (mostly
  OTP's own report formatting and the 100 ms merge window). The event reads
  `KeyError "key {:missing, 70} not found"` with 5 stack entries and the last 200 of
  16,008 history events.
