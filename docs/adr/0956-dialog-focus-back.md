# 0956 — After a dialog opened from the command palette closes, the editor gets the keyboard back

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** V-02, F-03a · **Related:** ADRs 0623, 0951

## Context
In the `vim-mode` journey, Import from Neovim… (from the palette) → Read init.lua → Save
closed the dialog with focus on the workspace root, not the editor. The imported `jk`
could not be tried: keys reached no editor until the user clicked into it.

The cause is general:
- `run_payload` dispatches palette commands from the workspace root (ADR 0623). It then
  moves focus back to the editor, unless the command moved focus itself.
- A command that opens a dialog moves focus, so that step is skipped. gpui-component's
  dialog remembers the focus it was opened from, here the workspace root, and gives it
  back on close.
- Every dialog opened from the palette therefore left the editor deaf afterwards.

A first version used `cx.on_focus` on the root's handle. It never fired under the
journeys: gpui sends focus events with an empty path to a window that is not active,
which Xvfb windows never are. A check that does not depend on window activation is more
robust everywhere.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. After a palette command, remember whether it opened a dialog with a file open; in `render`, once no dialog is open, the root has focus and no view covers the editor, focus the editor** | one bool test per frame | one flag, one pure helper (`back_to_editor`) with a unit test; beside ADR 0623's render-time check | every palette dialog hands the keyboard back | a dialog that sends focus elsewhere (a panel) keeps that: only the root's focus is moved |
| B. Each dialog's close handler focuses the editor | — | 23 call sites to keep right | — | the next new dialog forgets |
| C. A focus listener on the workspace root | — | — | — | does not fire for an inactive window (journeys, and a window behind another) |

## Decision
A (`Workspace::dialog_refocus`, `back_to_editor` in `workspace.rs`). The flag is set only
by palette commands and cleared when their dialog has gone.

## Consequences
- `vim-mode` passes "the editor has focus again" after the import, and the imported `jk`
  leaves insert mode at once.
- Unit test `focus_goes_back_to_the_editor_only_after_the_palette_dialog`.

## How to overrule
Remove the `dialog_refocus` block in `Workspace::render` and its assignment in
`run_payload`.
