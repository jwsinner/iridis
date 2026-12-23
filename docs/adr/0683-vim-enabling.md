# 0683 — Vim mode is off by default; `editor.vim`, a palette toggle and a first-run switch turn it on

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0274, 0634

## Context
V-01: a setting `editor.vim on|off`, a palette toggle, and a "Use Vim keys?" question on
the first-run sheet; off by default. The first-run sheet is a dialog whose actions do not
reach the workspace's handlers, and N-01 edits the same sheet.

## Decision
1. `Settings.vim` ↔ `editor.vim on` (written only when on; an unknown value is kept).
2. A `VimSetting(bool)` GPUI global is the switch. The workspace observes it and calls
   `Editors::set_vim`. `set_vim_setting(on, cx)` sets it and saves the setting; the
   palette's Toggle Vim Mode and the first-run switch call it.
3. At launch the loaded setting sets the global only when on, so an answer on the
   first-run sheet given before the file is read is not undone.
4. The first-run change is one additive row (`whats_new::vim_row`).

## Alternatives considered
- **An action from the dialog.** Dialog actions do not reach the workspace (ADR 0634).
- **A setting read per keystroke.** Rejected: the interceptor exists only while on.

## Consequences
- Turning Vim on or off takes effect at once, without a restart.
