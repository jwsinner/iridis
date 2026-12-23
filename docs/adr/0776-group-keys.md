# 0776 — Group keys: VS Code's, with ⌃⌘\\ for Split Right on macOS and Ctrl+Alt+Up/Down left to the editor

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0454, 0555

## Context
The ticket names Ctrl+\\ / ⌘\\ for split, Ctrl+K arrows and Ctrl+1/2/3 for focus, and
Ctrl+Alt+arrows to move a tab. On macOS ⌘\\ is already Toggle Breakpoint (Xcode's key, ADR
0555). gpui-kit's editor binds Ctrl+Alt+Up/Down (Windows/Linux) to Add Cursor Above/Below;
the editor context is deeper than the workspace, so a workspace binding there would never
fire. Linux uses Alt+Left for Navigate Back.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. ⌘\\ splits on macOS, breakpoint moves | — | — | — | breaks DBG-10's Xcode set and its docs |
| B. ⌃⌘\\ splits on macOS (VS Code has no ⌃⌘\\; Xcode uses ⌃⌘ for editor layout); Ctrl+\\ elsewhere | — | the label goes through `group_keys` like `debug_keys` | — | none |

## Decision
B.
- Split Right: Ctrl+\\ (⌃⌘\\ on macOS). Split Down: Ctrl+K Ctrl+\\ (⌘K ⌘\\).
- Focus: Ctrl+K Left/Right/Up/Down (⌘K arrows); Ctrl+1/2/3 (⌘1/2/3).
- Move tab: Ctrl+Alt+Left/Right (⌃⌘←/→ on macOS, VS Code's macOS keys). Up/Down are in
  the palette only; Ctrl+Alt+Up/Down stay the editor's multi-cursor keys.
- Moving a tab towards a side with no group creates one there (VS Code), unless it is the
  group's only tab.
- Every key is in the palette and editable in keymap.txt; the tests that every action is
  reachable, that palette shortcuts are the default bindings and that no two bindings
  collide all cover them.

## Reasoning
2. Developer experience: VS Code's keys are what most users know; IntelliJ users rebind.

## Consequences
- The demo READMEs list ⌃⌘\\ for macOS.
