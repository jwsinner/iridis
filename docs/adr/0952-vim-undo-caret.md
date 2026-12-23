# 0952 — Vim `u` and Ctrl+R leave a caret at the change's start, not the restored text selected

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** V-01, F-03a · **Related:** ADRs 0620, 0950, 0951

## Context
The `vim-mode` journey (ADR 0951) does `:5`, `dd`, `u`, then `:5` again. The second `:5`
showed `:'<,'>5` and failed with "E492: Not an editor command: 5".

The cause:
- Vim mode carries out `u` by dispatching the editor's own Undo (`Effect::Undo` in
  `editor/vim_keys.rs`). gpui-kit's undo selects the text it brings back.
- The caret observer (`vim_caret_moved`) treats a non-empty selection in normal mode as a
  mouse selection and enters visual mode.
- So after `u` the user was in visual mode without knowing it. The cursor sat at the
  start of the next line, `A` appended there, and `:` prefilled the visual range `'<,'>`.

Vim leaves normal mode after `u`, with the cursor on the first changed character
(`:help u`; the same for `CTRL-R`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. After the Undo/Redo dispatch, collapse the editor's selection to its start** | one selection read per `u` | 5 lines in the effect handler and a pure `history_caret` helper with a unit test | `u` behaves like Vim: normal mode, cursor on the change | none found: the observer runs after, sees an empty selection and adopts the caret |
| B. Ignore selections in `vim_caret_moved` for one event after `u` | — | a timing flag between the handler and the observer | — | breaks if the editor emits more than one caret event per undo |
| C. Change gpui-kit's undo to restore a caret | — | a change in a dependency we do not own | — | every non-Vim user loses the selection that shows what came back |

## Decision
A. `Effect::Undo`/`Effect::Redo` collapse the selection to its start after dispatching.
Without Vim mode nothing changes: Ctrl+Z still selects what it restored.

## Consequences
- The journey's `u`, `A`, `.`, `uu` and `:w` steps pass.
- Unit test `undo_selection_collapses_to_the_change_start` (`editor/vim_keys.rs`).

## How to overrule
Remove the collapse after the Undo/Redo loop in `editor/vim_keys.rs`.
