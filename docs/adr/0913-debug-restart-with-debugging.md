# 0913 — "Restart with Debugging": one wording, a reason per cause, the same kind of run

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0551, 0910, 0912

## Context
DBG-10's Debug view had "The App Runs Without the Debugger" with a "Restart with
Debugger" button for any Run, and "This VM Cannot Be Debugged" for an engine that was
not there. With `+D` on launches, the remaining cases have different causes and the user
needs to know which (and whether a restart helps at all).

## Decision
- The button reads **Restart with Debugging** everywhere (VS Code and IntelliJ say
  "Restart"/"Rerun" with "Debug"; "with Debugging" reads as what changes).
- The body says why, per `NotDebuggable`:
  - `Setting`: started without the engine because Debugger on Launch is off;
  - `Plain`: Run Plain runs no IDE helper;
  - `NoHelper`: the helper is not connected (detached, or it never attached);
  - `NoEngine`: `+D` was asked for but the VM has no engine (an emulator that ignored it);
  - `Otp(v)`: no restart helps; the OTP 29 page (Open Toolchain…) instead.
  Each restart text ends with "your breakpoints are kept".
- Restart stops the run and starts **the same kind** with `+D`: IEx stays IEx, Run and Run
  Plain become Run (with the helper). If nothing runs any more, it starts at once.

## Alternatives
- **One generic text.** Rejected: "needs OTP 29 and +D" does not tell a user on OTP 29
  with the setting off what to do.
- **Restart silently on Debug.** Rejected: a restart drops the VM's state; it must be the
  user's choice.

## Consequences
- The empty state is a short sentence per cause; screenshots
  `docs/demo/img/dbg09-restart-*.png`.

## How to overrule
`debug_ui::panel::not_debuggable` (texts) and `DebugEvent::Restart` in
`debug_ui/workspace_glue.rs` (kind kept).
