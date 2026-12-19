# 0516 — Generators: unsaved buffers are saved or left before Preview; at Apply they are conflicts, as are files changed on disk

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
The generator reads files on disk; the user may have unsaved edits (for example in
`router.ex` or the context the generator injects into), may change files while it runs,
and may edit between Preview and Apply.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Feed unsaved buffers into the scratch | — | The diff would be against text that is not on disk; Apply would overwrite the unsaved edits or need a merge | — |
| B. Auto-save before Preview | — | Saves without asking | — |
| **C. Before Preview, the existing "Save All and Run / Run Without Saving / Cancel" prompt; at Apply, every included file is checked: unsaved in an editor, changed on disk, changed during the run, missing, or (new file) already there are conflicts that stop the whole apply** | Checks on a worker | Nothing is overwritten silently; Save All in the conflict banner | Conflict badges on the rows |

## Decision
- Preview goes through `with_saved` (the prompt runs use, C-05).
- Apply: unsaved editor edits to a file the change writes are `Unsaved` conflicts, found on
  the UI thread from the editors' dirty flags; the rest (`ChangedOnDisk`, `Missing`,
  `Exists`, `ChangedDuringPreview`) are found on a worker by `ChangeSet::check`, which runs
  before any write. Any conflict among ticked files stops the apply; the rows get badges and
  the banner says what to do (untick, Save All, or Preview Again).
- Files never half-applied: all checks pass first, writes are atomic per file, a failure
  rolls back.

## Consequences
A user with unsaved work in a file a generator edits must decide: save, untick, or discard.
