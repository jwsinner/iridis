# 0825 — Stage/Unstage/Discard Hunk from the editor: the hunk at the cursor (or the selected rows) of a context-0 diff of the buffer; Discard edits the buffer (undoable) instead of the file

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0221, 0813, 0827

## Context
gitsigns-style keys (`]h`, `<leader>ghs`, `<leader>ghr`, ADR 0827) and the palette act on
"the hunk at the cursor" while the user is in the editor, not in the diff view.

## Research
- The editor's change markers (ADR 0221) come from a diff of the index against the
  buffer. A diff with context 0 gives hunks that are exactly the marked runs.
- With a selection, gitsigns stages the selected lines; `LineSelection::rows` takes the
  changes on those rows (added rows and the removed lines just above them).
- **Discard in the editor.** Writing the file under an open, possibly dirty buffer would
  either lose the unsaved edits or make the buffer stale. Editing the buffer instead
  (replace the changed middle, `minimal_edit`) keeps undo working and leaves saving to
  the user, as gitsigns' `reset_hunk` does.
- **Unstage at the cursor.** The cursor is in the working text; the staged hunk is in the
  index text. Rows are mapped to index lines through the unstaged diff
  (`write::old_line_of`), then the `HEAD` → index hunk there is unstaged. When the
  unstaged and staged changes overlap the mapping is approximate (listed).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Context-0 diff of the buffer; stage/unstage via ADR 0813; discard as a buffer edit after a confirmation** | One diff per command | Undo works; unsaved text kept | Same feel as gitsigns | Unstage mapping approximate on overlaps |
| B. Open the diff view and ask the user to select | — | Extra step | — | — |
| C. Discard by writing the file | — | Loses unsaved edits or desyncs | — | Data loss |

## Decision
**A.** `workspace_git_ops::git_hunk_op`: in the diff view the selection or hunk there wins;
in the editor, the buffer's diff (dirty buffers use their text). Stage File / Unstage File /
Discard File Changes… act on the active file.

## Consequences
- Discard Hunk asks first and is one undo step.
- Staging from a dirty buffer stages the buffer's lines (what the markers showed).

## How to overrule
`git_hunk_op` is the single entry.
