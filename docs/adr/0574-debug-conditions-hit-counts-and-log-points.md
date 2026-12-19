# 0574 — Conditions, hit counts and log points

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05 · **Related:** ADRs 0570, 0572

## Context
Conditional and log breakpoints are evaluated at every hit, so their cost per hit
matters; a condition that fails must never be swallowed.

## Decision
- **Where.** The guard sends the hit to the agent; the agent spawns a *decider* with the
  breakpoint's plan. The decider reads only the variables the condition and message
  read, runs them, and answers; the agent resumes the process or pauses it.
- **Compiled once.** A condition is compiled at its first hit into `fn a, b -> expr end`
  over the variables it reads that exist in the frame, cached on the breakpoint by
  variable set (invalidated when the options change). The decider's context (the
  module's variable table and hygiene only) is built once per module instrumentation.
- **Errors stop.** A condition that does not compile, raises, or runs past 1 s stops the
  process with `condition_error` and emits BREAKPOINT_ERROR; the breakpoint counts
  `errors` and keeps `last_error`. A syntax error is reported at the first hit.
- **Hit counts** count the hits whose condition held (`count`): `ge` N stops from the
  N-th on, `eq` N at the N-th only, `every` N at every N-th. Changing the options resets
  the count.
- **Log points** are breakpoints with a `log` message (`#{expr}` interpolates): they emit
  LOG and never stop. A message that fails is counted as a log error, never stops. At most
  1,000 messages a second per agent; the rest are counted in `log_dropped`.

## Consequences
- Measured per hit (docs/perf/dbg-05-values.md): a false condition about 23 µs, a log
  point about 79 µs, a hit count alone about 2 µs. A loop with a conditional breakpoint
  runs about 10,000 times slower than without, as in other BEAM debuggers; the UI should
  say so for hot lines.
