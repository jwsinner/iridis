# 0602 — Break on raise: raise points in instrumented modules

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0492, 0560, 0603

## Context
"Pause where the exception is raised, with its variables" needs the process stopped
before the raise, in the raising frame. `erl_debugger` only stops at breakable lines.
Tracing an exception (`exception_from`) reports it after the frame is gone, so the
variables are lost.

## Decision
- **Raise points.** When the agent instruments a module (recompiled from debug_info with
  `beam_debug_info`), `iridis_dbg_beam:rewrite/1` puts a breakable line before every
  `erlang:error/1,2,3`, `throw/1`, `exit/1` and `raise/3` call. The reason is bound to a
  hidden variable first, so the stop can show it:

  ```erlang
  '_iridis@rN' = R, '_iridis@rN' (at line L + K * 16#200000), erlang:error('_iridis@rN', ...)
  ```

  K is 1 for error, 2 for throw and 3 for exit. Elixir's `raise` compiles to
  `erlang:error/1,2`, so it is covered.
- **Enabled only while break on raise is on** (BEAM_OPTIONS). `sync_raises/2` turns the
  lines on or off in instrumented modules. Off, they cost nothing: a disabled breakable
  line is free.
- **Hidden elsewhere.** Breakpoint resolution and steps skip lines at or above `0x200000`
  (`iridis_dbg_table`). Frames map such a line back to the site's line and drop the
  `_iridis@*` variables.
- **The stop.** It has `reason => raise` and `raise => #{class, kind, message, preview,
  caught_by}`.
  - `kind` and `message` use Elixir names (ADR 0604).
  - `caught_by` is the first frame below with a handler, best effort.
- **Continue only.** STEP and RUN_TO at a raise stop are refused (`raise_stop`): the next
  instruction is the raise, so the step would land in the handler or nowhere. The
  toolbar disables them with a tooltip, and the model refuses them too.
- **Notices, not stops, elsewhere.** A raise in an uninstrumented project module gives a
  notice through the recorder (ADR 0603). The recorder skips the notice for a raise the
  agent stopped at (`raise_stopped/3`).

## Alternatives
- **Stop on `exception_from` trace.** Rejected: the frame is already gone.
- **Instrument every project module at attach.** Rejected: recompiling everything costs
  seconds on a large project, and modules load lazily in dev.
- **Rewrite only `raise` (Elixir).** Rejected: `throw`, `exit` and Erlang `error` calls in
  the same modules would be missed.

## Consequences
- Instrumented modules have a few more breakable lines. Their code is otherwise the same,
  and the lines are off while the option is off.
- The gated test pauses at `beam_lab_controller.ex:13`, the `raise` line, with
  `x = 10`, `y = 20`, `n` and `conn` (cookies masked). The stop arrives 8–33 ms after the
  request, depending on load. Step is refused, and continue gives the 500.
