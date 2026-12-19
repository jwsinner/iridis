# 0514 — Generators: one undo for the whole generation; it restores, deletes what was created, keeps what changed since

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
Applying is one undo (acceptance), across up to dozens of files, some new. Editor undo is
per buffer and cannot delete a file. The user may edit a generated file before undoing.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Only per-editor undo | — | New files stay; closed files cannot be undone | — |
| B. `git checkout`/`git clean` | — | Needs git, clean tree; would discard unrelated work | — |
| **C. `Applied` keeps every file's before and after bytes; Undo restores files still as applied, deletes created files and their new empty folders, and leaves files edited since (after asking)** | 5–6 ms (live, 9 files), 13 ms (auth, 26 files) | One step, safe with later edits | One button; palette "Undo Last Generator" |

## Decision
- `Applied::undo(keep_changed)`: a file still exactly as applied gets its `before` back
  (or is deleted when it was new); folders apply created are removed when empty. A file
  changed since is never overwritten (the rule of ADR 0313): `undo_check` lists them and the
  workspace asks "Undo the Rest / Cancel" first; unsaved editor edits to those files count
  as changed.
- `redo_set()` turns an undone apply back into a change set; Redo writes the same bytes.
- Open, clean tabs follow both ways as one editor edit (ADR 0517), so the editor's own undo
  also works per file.
- The workspace keeps the last apply after the view closes; "Undo Last Generator" is in the
  palette.

## Consequences
The gated tests apply and undo both generators and assert the project tree is byte-for-byte
what it was (created folders gone, edited files restored).
