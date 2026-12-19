# 0474 — Reload state in the UI: a badge on the session it belongs to, a status-bar notice on the outcome

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-10, under spec §13.0 · **Tickets:** C-10

## Context
The reload state of ADRs 0470/0471 must be visible without hunting for it. Two other lanes
are active at the same time: U-01/B-07 restyle the shell, run dock and runtime view and own
design tokens, and C-15 works in `hex_ui`. C-10's UI must be small, local and reuse
existing styles.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A badge in the session's own header (console header; terminal tab strip), plus one status-bar notice when it reaches an outcome (chosen)** | A short string per session, rebuilt only on transitions | The state is next to the output it describes; the notice catches the user's eye in the editor | Uses the existing muted/warning/success/danger colours, U-01's `text_caption` ("badges, timings") and the kit's `Tooltip`: no new tokens | — |
| B. A permanent status-bar item | Same | Far from the session; with two sessions it is ambiguous | Competes with U-01's status-bar redesign | Conflicts with the other lane |
| C. Editor gutter/inline markers on the saved file | Per-file state, redraws | Nice for "this file is not loaded yet", but C-10 has no per-file loaded set without module→file maps | Needs new styles | Scope |

## Decision
A.
- **Badge:** `iterate::badge(id, &Status, cx)` renders the status's short text (for example
  "saved · Recompile", "recompiling…", "reloaded · 0.31 s", "compile error"). Its colour is
  set by `Level` (Busy: muted, Pending: warning, Ok: success, Error: danger). The
  tooltip has the detail sentence.
- **Where:** the runtime console header shows it, and so does the terminal tab strip for
  the tab with a session. A **Recompile** button sits next to it when the session is IEx
  and alive.
- **Status-bar notice:** posted when a session's level changes to Ok (*reloaded*, or *up
  to date* after a Recompile) or to Error (*compile error*), with the detail sentence
  (module count and time after the save, or the file). It is not posted for pending, busy
  or *compiled elsewhere* states.
- **No keybinding in this branch** (ADR 0471 proposes one for U-01's table).

## Consequences
- U-01/B-07 can restyle the badge in one function.
- A per-file "not loaded yet" marker is left for later. It needs module-to-file data
  (Expert or the index) that C-10 does not have.
