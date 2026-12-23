# 0920 — Startup settings reads are detached tasks (they were cancelled by `open_folder`)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 (found by its screenshots) · **Related:** ADRs 0590, 0917

## Context
`Workspace::new` reads settings off the UI thread in `format_init` (format on save,
completion keys, editor toggles, Vim mode), `lint_init` (Credo on save) and DBG-09's
`debug_launch_init`. Each pushed its task into `Workspace::tasks`. When Iridis starts with
a folder (a path on the command line, or the restored session), `open_folder` runs right
after these calls and clears `tasks` (`self.tasks.retain(|_| false)`), which drops — and so
cancels — the reads before they run. The DBG-09 screenshot run with
`debug.enable_on_launch off` started `+D` anyway; the log showed the read never applied.
The same applied to `format.on_save`, `editor.completion_accept`, the editor toggles,
`vim` and `credo.on_save` on such starts (the palette toggles still worked for the session).

## Decision
The three startup reads are `detach()`ed. They hold only a weak handle to the workspace,
so a detached task that outlives it does nothing.

## Alternatives
- **Read synchronously in `new`.** Rejected: file I/O on the UI thread at startup.
- **Stop clearing `tasks` in `open_folder`.** Rejected: those are the old folder's tasks,
  and cancelling them is intended.

## Consequences
- Settings from `settings.txt` apply on every start. Verified with the DBG-09 screenshot
  run (log `debug: debugger on launch: off`, then `+D for the debugger: Off(Setting)`).

## How to overrule
Move the reads into a startup-scoped task list of their own.
