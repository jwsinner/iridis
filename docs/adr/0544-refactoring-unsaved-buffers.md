# 0544 — Refactoring and unsaved work: plans read the buffers; Apply saves a buffer it changes if it still holds the text planned on; Undo gives the buffer its unsaved text back; moved tabs follow their file

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-19, under spec §13.0 · **Tickets:** C-19

## Context
A rename must include unsaved buffers. The user who just typed a call to
`Organizations.get_role/2` and presses Shift+F6 expects it renamed. C-17 instead treats
unsaved buffers as conflicts (ADR 0516), because a generator reads the disk. A refactoring
reads text, so it can plan on the buffer.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. As C-17: unsaved buffers are conflicts | — | Forces a save first, and a rename misses what was just typed | — |
| B. Plan on buffers, apply as editor edits to dirty tabs and as disk writes to the rest | — | Mixed state: part of the change unsaved, undo split between editors and disk | — |
| **C. Plan on buffers (overlays); Apply writes the after text to disk for every file (so the buffer is saved with the change) and the tab adopts it as one edit, clean; Undo writes the old disk bytes back and puts the unsaved text back in the buffer (dirty again)** | Buffers are rope clones, turned into text on the worker | The change is whole and on disk; one undo; nothing typed is lost | The row says "unsaved: Apply saves it" |

## Decision
- **Overlays.** The view's planning input has every dirty tab's text under the project
  root (`Project::with_overlays`). A file with an overlay is read from it. A new unsaved
  file is planned on too.
- **Stale check at Apply (UI thread, O(files)).** A file planned on its buffer must still
  hold that text. A file planned from disk must not have become dirty since. Otherwise
  Apply refuses with "changed since the preview" and offers Preview Again, which re-reads
  the editors. The change set then checks the disk bytes (ADR 0543).
- **After apply.** An open tab of a moved file follows it (`Editors::retarget`: the same
  document, its undo history and cursors kept; the language server sees a close and an
  open). Every open tab adopts the written file as one editor edit of the changed span
  (`adopt_refactored`, like C-17's `adopt_written`, but allowed on a dirty tab whose text
  is the one planned on). It is clean afterwards.
- **After undo.** Moved tabs go back. A tab that was unsaved before the apply adopts the
  restored file, then takes its old unsaved text as a second edit (`restore_unsaved`), so
  it is dirty again with exactly what it held. Tabs edited since the apply are kept, as
  files changed on disk are.
- The view keeps the project it read first while the user types (reads cached). Apply's
  checks catch anything that changed meanwhile.

## Consequences
Checked with the driver on hexpm: an unsaved comment in `organizations.ex`, then Rename
Function. Apply leaves the tab clean with the comment and the new name, on disk too. Undo
leaves the tab dirty with the comment and the old name, and the disk file's MD5 equals the
original.
