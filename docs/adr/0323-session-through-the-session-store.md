# 0323 — The session moves to `ide_fs::session::SessionStore`: per-tab view strings, layout lines, throttled saves

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** B-06 (session restore leftovers: open files, cursors, layout; `crates/ide-fs/README.md` GUI step 5)

## Context
The app kept `session.txt` (folder, tabs, active tab) and wrote it on every active-tab
change. B-06 asks for cursors and layout too, through ide-fs's `SessionStore` (JSON per
root, `last.json`, atomic writes), saved about a second after a change and on quit.

## Research
- `SessionStore::load_last` is two small reads (~20 µs); `save` writes two files atomically.
- The cursor observer fires on every editor notification; saving per keystroke would put a
  JSON write per keystroke on the background executor.
- Byte offsets go wrong when the file changed while the IDE was closed; line:column moves
  with edits above only by the lines they add — what VS Code's view state does too.
- Restoring a selection without focusing: gpui-base's
  `set_selected_range_with_direction` (no focus) and `set_scroll_y_f64` (deferred to the
  next layout). `set_cursor_position` focuses, so it is not used for background tabs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Store per folder; view string `1 <anchor L:C> <head L:C> <scroll y>`; layout lines (`nav <tab>`, `nav-hidden`, `bottom <panel>`, `expand <folder>`); one-second timer started by the first change, the save takes the state at its end; identical states skipped; synchronous save on quit** | One comparison per change; ≤ 1 write/s; startup read unchanged in cost | Readable JSON; old files still read | Cursor, scroll, tab and folders come back | A crash loses < 1 s |
| B. Debounce (restart the timer per change) | Same writes | Same | Same | Typing for minutes never saves |
| C. Save per change | One write per keystroke | Simplest | Same | Disk churn |

## Decision
Option A. `paths::Session` reads `SessionStore::load_last()` (falling back to the legacy
`session.txt`, then `last-folder.txt`); `paths::save_session` writes. `Editors::
session_docs` builds documents with view strings and disk stamps
(`doc.disk_stamp().map(Into::into)`); `set_restore_views` applies each view as its tab is
inserted (clamped to the current text; skipped when a line was asked for). The Files tree
restores expanded folders (loading unloaded ones; folders below one still loading are
retried on its next snapshot). Folders opened after startup restore their saved tabs and
layout when no tab is open. The Search tab is not restored on the startup path (its panel
is created on first show).

## Reasoning
1. **Performance.** The startup read is the same size; per-keystroke cost is a timer check.
2. **Developer experience.** One format owned by ide-fs; the UI strings are opaque to it.
3. **UI polish.** Reopening a project looks like closing it.

## Consequences
- The view string has a version prefix (`1`); unknown versions are ignored.
- The navigator width and split sizes are not saved yet (resizable state is internal to
  gpui-component).

## How to overrule
Restart the timer per change (B) in `Workspace::save_session`, or save per change (C).
