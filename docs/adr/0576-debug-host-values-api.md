# 0576 — Host API for evaluation, watches, options and value pages

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05 · **Related:** ADRs 0532, 0566, 0577

## Context
DBG-10 builds the variables, watches and breakpoint panels at the same time. The API must
be small, return at once, and fit the snapshot model (ADR 0532).

## Decision
- `evaluate(h, frame, expr) -> EvalId`, `add_watch(expr) -> WatchId`,
  `remove_watch(id)`, `set_breakpoint_with(file, line, module, scope, options)`,
  `set_breakpoint_options(file, line, options)`,
  `fetch_value(h, target, path, offset) -> ValueToken`. Ids come from the session, so a
  caller knows what to look for before the answer.
- Answers live with the paused process's stop (`p.eval`, `p.watch`, `p.value`), at
  most 32 evaluations and 32 value answers each. A new stop starts empty. Watches are
  evaluated in one EVALUATE per stop (top frame); a new watch is evaluated in up to 16
  paused processes at once. While more than 256 requests are queued, a stop's watches are
  `Skipped` (a breakpoint storm queues no evaluations).
- Failures of these requests show where they were asked (`EvalState::Failed`, the value's
  `Err`), not in `last_error`.
- `snapshot.evaluation` (`EvalGate`), `snapshot.watches`, `snapshot.logs` (1,000),
  `Breakpoint.options` and `Breakpoint.report`.

## Consequences
- `CommandError` gets no new variant: the trust refusal is `Failed { code:
  Some(EVALUATION_OFF) }`, so exhaustive matches in the UI keep compiling.
