# 0912 — Attach semantics: Run does not attach; Debug on a running debuggable app binds it at once

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0530, 0551, 0910, 0913, 0919

## Context
With `+D` on every Run (ADR 0910) the helper's connection already carries a DEBUG lane
(ADR 0530), and the debug agent starts on the first DEBUG request. The question is when
the debugger binds to a run that was started with Run.

## Decision
- **Run never attaches by itself.** Breakpoints in the gutter are kept but not armed while
  only Run is going, as in IntelliJ and VS Code (Run ignores breakpoints, Debug honours
  them). Nothing in the VM changes until the user asks: no agent, no instrumented module,
  no `erl_debugger` registration.
- **Debug on a running app** (toolbar bug, F5 / ⌃⌘Y with nothing paused, the RUN console's
  Debug button, the Debug view's Attach Debugger, the palette's Debug) asks
  `RuntimeService::debug_attach()`:
  - `Now(serial)`: the VM has the engine (`+D` and the helper's `CAP_DEBUG`). The run is
    marked as debugged, its DEBUG lane goes to the session (`bind_running`), breakpoints
    are armed; the status bar says "Debugger attached to the running app (no restart)".
    Same OS process, same node.
  - `AtHelper(serial)` (the VM is booting with `+D`) and `Starting` (the Run is still
    compiling): bound when the helper connects, like a Debug start.
  - `Restart(why)`: the Debug view explains why and offers Restart with Debugging (ADR
    0913). OTP < 29 shows the OTP page instead.
  - `Bound`: shows the Debug view.
- **A breakpoint set while an attachable Run is going** shows, once per run, "Breakpoints
  arm when the debugger attaches: Debug (F5) attaches to the running app without a
  restart".
- **Stop** in the Debug toolbar still stops the VM (the IDE owns it); **Detach** (DBG-10)
  leaves the app running with its original modules.

## Alternatives
- **Arm breakpoints automatically in every `+D` Run.** Rejected: a stray breakpoint would
  pause a request the user only meant to run, the agent would be loaded into every Run,
  and Run would stop meaning "run".
- **Attach on the first breakpoint set.** Rejected for the same reason, and setting a
  breakpoint would become a side effect on a live server.
- **A separate "Attach to Process" dialog.** Rejected for the IDE-started app: there is
  exactly one, the IDE knows it. Remote and external nodes are DBG-11.

## Consequences
- Attach costs one DEBUG round trip and the instrumenting of the breakpoint modules
  (measured on the `phoenix` fixture, host load 4–25: attach 0.5–1.1 ms, breakpoint armed
  20–52 ms; in the GUI the attach itself took 23 µs on the UI thread).
- `Slot::debug` now means "the debugger is (or is to be) bound to this run", set by Debug
  or by attach.

## How to overrule
Change `Workspace::debug_attach_running` (`crates/ide-ui/src/debug_ui/workspace_glue.rs`).
