# 0623 — Keyboard focus is never left on nothing: palette commands hand focus back to the editor, views that close go through `close_aux`, and the workspace takes focus when its holder was dropped

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0620, 0621, 0486, 0487

## Context
The F-03a journeys found three ways to lose keyboard focus. All of them are real bugs a
keyboard user hits.

1. **After New Project → Create**, the wizard (which held focus) was dropped with
   `aux = None`. The window had no focused element. Key events then dispatch from the
   window root, above the workspace's key context, so Ctrl+P, Ctrl+Shift+P and every
   other shortcut did nothing until the user clicked somewhere.
   `open_folder` had the same `aux = None`.
2. **Replacing one editor-area view with another.** The hex package view's Add Dependency
   button was replaced by the fetch panel. Focus pointed at a dropped element, with the
   same effect.
3. **Every command run from the palette** focused the workspace root so the action could
   reach its handler (`run_payload`), and left focus there. After "Format Document" or
   "Show Test Results", typing, Ctrl+Home and the other editor keys went nowhere until the
   user clicked the editor.

## Research
- **VS Code.** The command palette restores focus to the previously focused editor after
  the command, unless the command moved focus.
- **Zed.** Modals restore the previous focus on dismiss (`ModalLayer` keeps
  `previous_focus_handle`).
- **GPUI.** `Window::focused` returns `None` once the focused handle's owner is dropped.
  `Window::dispatch_action` is deferred and captures the focus at call time.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Fix each path (Created and `open_folder` through `close_aux`; palette commands: after the deferred dispatch, if focus is still on the workspace root and no view covers the editor, focus the active editor) plus a net in `Workspace::render`: no focused element, so focus the workspace** | One `focused()` check per workspace render | Shortcuts always work | Matches VS Code | The net is coarse: it picks the workspace, not the "previous" element |
| B. Track the previous focus for every view | — | Exact | — | Every view must cooperate; a lot of plumbing |
| C. Only the net | — | Palette commands still leave the editor without focus | — | — |

## Decision
- **A.**
- Found later in the same journeys:
  - **A replaced view can keep its focus handle alive.** The workspace owns many views.
    `Window::focused` is then not `None`, but the handle is no longer drawn. When the
    editor-area view changes, `render` registers a check for after the next frame: if
    the focused handle was not drawn in it (`FocusHandle::is_rendered`), the workspace
    takes focus.
  - **Run in IEx focused the terminal seconds later,** when the VM started, even after the
    user had gone back to the editor, so the next keystrokes went to IEx. The deferred
    focus now applies only if focus is still on the console, where Run in IEx put it.
- The journey probe reports `focus` (editor / workspace / in-workspace /
  outside-workspace / unrendered / none). Go to File in the journeys waits for
  `focus == editor`.

## Consequences
- After a palette command the editor has focus again, unless the command focused
  something else, such as the terminal or a search input, or opened a view in the editor
  area.
- A view that replaces another and wants focus should still focus itself on open.

## How to overrule
Revert the edits in `workspace.rs` (`run_payload`, `render`, `open_folder`),
`new_project/workspace_glue.rs` and `runtime_ui/console.rs` (`attach_terminal`).
