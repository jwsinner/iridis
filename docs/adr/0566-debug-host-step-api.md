# 0566 — Host step API: four calls, a stepping set, stop reason `Step`

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-04, under spec §13.0 · **Tickets:** DBG-04 · **Related:** ADRs 0532, 0534, 0560, 0563

## Context
DBG-10 (the UI) wires its step buttons to `ide-debug` at the same time as DBG-04 is built.
The API must be small and stable, and must fit the snapshot model of ADR 0532. Commands
return at once, and the snapshot shows the result.

## Decision
- **Calls on `DebugSession`.** All take a paused `ProcessHandle`, return
  `Result<(), CommandError>` at once, and are refused as `NotPaused` or `Stale` like
  `resume`:
  - `step_over(h)`, `step_into(h)`, `step_out(h)`;
  - `run_to(h, file, line)`. The module comes from the workspace index's spans of that
    file (`locate::module_at_line`) on the session worker.
  - `run_to_module(h, file, line, module)` when the caller knows it.
  - `set_step_packages(Vec<Box<str>>)` (ADR 0564).
- **Snapshot.**
  - `stepping: Arc<Vec<Stepping>>` lists the processes running a step. Each entry is
    `{handle, kind, since_ns, continued_in}`. `snapshot.stepping(h)` looks one up.
  - A process is in `paused` or in `stepping`, never both. The RESUMED for a step (`reason
    => step, step => Kind`) moves it to `stepping`. Its next STOPPED moves it back.
  - STEP_ENDED and PROCESS_EXITED remove it.
  - STEP_CONTINUED sets `continued_in`.
- **Stops.**
  - A step's stop has `StopReason::Step` and `stop.paused.step: Some(StepInfo {kind,
    from, t_step_ns})`. `from` is set when the step continued from another process.
  - `Paused.breakpoint` is `None` for step stops.
- **Errors.**
  - A refused run to cursor (`status => unverified`) leaves the process paused and sets
    `last_error` to `Failed { method: RUN_TO, message }`.
  - An engine without STEP answers UNKNOWN_METHOD. That becomes `last_error`, and the
    process stays paused.
- **Cancelling.** `resume(h)` on a stepping handle cancels its step (CONTINUE).

## Consequences
- DBG-10 adds a match arm for `StopReason::Step`. It shows the stepping set as "running
  (step over)" and the "continued in process X" link.
- DBG-10 adds `step` and `run_to_cursor` to the engine's feature list when the branches
  merge.

## How to overrule
Add a `step_into_target` call when ADR 0562's "step into specific" lands. The existing
calls do not change.
