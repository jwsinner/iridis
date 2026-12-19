# 0543 — Refactoring plans: what is shown is what is written, through C-17's change set; one undo restores every file and moves files back; C-17's preview generalised

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-19, under spec §13.0 · **Tickets:** C-19 (reuses C-17, ADRs 0512, 0514)

## Context
The founder's bar: every refactoring shows a multi-file preview, applies as one undo with
file moves included, and the preview equals what is applied. C-17 already has a change set
with checked, atomic apply and a whole-change undo, and a diff view. C-17 must not break.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Apply as editor edits only (one undo per open tab) | No disk I/O for open tabs | Closed files need another path; the undo is per tab, and moves are not undoable | — |
| B. A new apply/undo for refactorings | — | Two code paths for the same safety rules | — |
| **C. `Plan` → `ChangeSet` (C-17): Modified for edits; a move is Deleted(old) + Created(new); `apply` checks every file's bytes first, writes atomically, and rolls back on failure; `Applied::undo` restores** | Hexpm's module rename (62 files) applies in 42–131 ms in a debug build | One undo model for Generate and Refactor | One preview component for both |

## Decision
- `ide_refactor::Plan` has, per file (`FileEdit`):
  - the disk bytes it was planned against;
  - the text it planned on (the buffer's, when unsaved; ADR 0544);
  - the text after, the BOM, and the move target;
  - the usages (each edit's line, column, kind and excerpt).
- A plan also has its notes ("may also be affected") and its conflicts.
- `Plan::change_set(root, exclude)` is what Apply writes: the after bytes, with the BOM and
  line endings of the file kept. For an unchanged file with no move, nothing is written.
- Apply runs on a worker. `ChangeSet::apply` checks every file against the planned disk
  bytes and refuses all of it on any difference ("changed since the preview", with Preview
  Again). Then it writes atomically, creates folders and records them.
- Undo is `Applied::undo`:
  - Files still as applied get their old bytes back.
  - Created files (move targets) are deleted, and created folders are removed if empty.
  - Files changed since are kept, after asking (as C-17 does).
  - Undo Last Refactoring works after the view closes.
- **Preview generalised** (`crates/ide-ui/src/change_preview.rs`):
  - `PreviewFile {rel, from, kind, before, after}` is built from either a C-17
    `ChangeSet` (`PreviewFile::of_change_set`) or a plan.
  - `build()` makes the rows and the diff files; a move is one row and one diff
    (`old → new`, the old path in the diff header).
  - `file_row()` renders a row with its tick, badge and note, for both views.
  - Generate now calls these; its rows and behaviour are unchanged (C-17 tests pass).

## Consequences
- Byte-for-byte undo, moves included, is tested by property tests (rename then rename back
  is the identity, on a corpus with moves) and by the gated real-Mix tests (snapshot equal
  after undo).
- The diff the user ticks through is computed from the same `before`/`after` strings that
  Apply writes, so preview ≠ apply cannot happen silently. The gated tests also assert that
  the disk after apply equals the preview's after text.
