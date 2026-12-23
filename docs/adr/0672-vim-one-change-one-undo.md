# 0672 — One Vim change is one undo step: collapse by undo-then-redo-as-one-edit; dot-repeat records keys plus the inserted text

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0670, 0671

## Context
V-01: "Undo goes through the editor's undo, and one Vim change is one undo step." The
editor's undo manager is private to gpui-kit; it coalesces typing and makes every
`replace` an atomic step. A Vim change such as `ciw` + typing + Esc is a delete plus several
typing steps; `3.` or a block insert is several edits.

## Decision
1. **Every engine edit** is an `Effect::Edit` (one `EditorState::replace`, one step).
2. **A change in progress** counts its own edits and, through `observed_edit`, the
   editor's typing in insert mode.
3. **At its end**, if it took more than one step, the engine emits
   `Collapse { before, cap }`: the adapter dispatches the editor's `Undo` until the text
   equals `before` (at most `cap` times), then replaces the `diff(before, final)` window
   with the final text as one edit, and puts the caret back. If `before` is not reached
   (something else edited meanwhile), it redoes what it undid and leaves the steps alone.
4. **`u` and `Ctrl-r`** dispatch the editor's `Undo` and `Redo`; the engine then adopts
   and clamps the caret (`Vim::sync`).
5. **Dot-repeat** keeps the command's keys (`count`, register, operator, motion or text
   object), the inserted text as `InsertRecord { back, fwd, text }` (Backspace before and
   Delete after the start, then text), and a visual extent for visual operators. Replays
   feed the keys again with an internal marker that applies the record instead of reading
   typed keys, so `.` after `cw` + typing works however the text was typed (completion,
   auto-pairs).

## Alternatives considered
- **Group edits in gpui-kit's undo manager.** Not exposed (`undo_manager` is private),
  and patching the dependency is out of scope.
- **Keep the engine's own undo tree.** Rejected: two undo histories disagree as soon as an
  IDE action (format, rename) edits the buffer.
- **Record every key for `.`** (Vim's own approach). Fragile with native typing: the
  completion menu and auto-pairs change what a key does.

## Consequences
- One Vim change is one editor undo step, also through the IDE's Edit → Undo.
- A collapse costs `cap` undos plus one replace of the changed window, once per change.
- The suite checks every case for a single undo step and that `u` restores the text.
