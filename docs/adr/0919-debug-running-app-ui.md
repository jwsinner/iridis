# 0919 — Where "Debug the running app" lives in the UI

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0551, 0912, 0913

## Context
Attaching must be discoverable from where the user looks when the app is running: the RUN
console, the toolbar, the Debug view, the keyboard.

## Decision
- **Toolbar bug** and **F5** (⌃⌘Y on macOS) with nothing paused: Debug, which attaches
  when an app runs (tooltip "Debug the app, or attach to the running one").
- **RUN console header**: a **Debug** button next to Runtime/Detach/Stop while the run is
  alive and the debugger is not bound to it.
- **Debug view empty state** while an app runs that the debugger is not bound to:
  - debuggable: "The App Is Running" — "`<command>` runs with the debugger engine on.
    Attach to it without a restart…" and a primary **Attach Debugger** button;
  - not debuggable: "The App Runs Without the Debugger" with the reason (ADR 0913) and
    **Restart with Debugging**.
  The view follows the runtime service (`Workspace::debug_sync_running`, a few field reads
  per change, no VM call).
- After attach the view is the normal debugger; the status bar says "Debugger attached to
  the running app (no restart)".

## Alternatives
- **A separate "Attach" toolbar button.** Rejected: two bug icons; F5 and the bug already
  mean "debug this app".
- **An "Attach" item only in the palette.** Rejected: not discoverable.

## Consequences
- Screenshots `docs/demo/img/dbg09-*.png`, dark and light.

## How to overrule
`debug_ui/panel.rs` (empty states), `runtime_ui/console.rs` (button),
`workspace_chrome.rs` (tooltip).
