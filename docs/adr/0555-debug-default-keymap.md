# 0555 — Debugger keys: VS Code's on Windows and Linux, Xcode's on macOS; IntelliJ's as a keymap file

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 · **Related:** ADRs 0372 (macOS bindings), 0454 (user keymap)

## Context
The ticket asks for one default debugger keymap per OS, chosen between IntelliJ's and VS
Code's on Windows and Linux, and Xcode's on macOS, with the choice recorded.
The keyboard-reachability test must still pass.

## Research
- **VS Code** (Windows/Linux):
  - F5 continues, or starts debugging. Shift+F5 stops. F6 pauses.
  - F10, F11 and Shift+F11 step over, into and out.
  - F9 toggles a breakpoint. Ctrl+F10 runs to the cursor. Ctrl+Shift+D opens Run and
    Debug.
  - Visual Studio uses the same keys. So do most editors that copied them (Zed, Fleet's
    VS Code keymap, Sublime's LSP-DAP).
- **IntelliJ** (Windows/Linux):
  - F9 resumes. F8, F7 and Shift+F8 step over, into and out. Alt+F9 runs to the cursor.
  - Ctrl+F8 toggles a breakpoint. Ctrl+F2 stops. Shift+F9 starts debugging.
  - These keys are well known to JetBrains users only.
- **Xcode** (macOS):
  - ⌃⌘Y continues (pause and continue are one key). F6, F7 and F8 step over, into and
    out. ⌃⌘C runs to the cursor ("Continue to Here").
  - ⌘\ toggles a breakpoint. ⌘. stops. ⇧⌘Y shows the debug area.
  - Iridis gives ⌘. to Refactor This (C-19, ADR 0547), as VS Code does for its quick fix
    list, so Stop moves to ⇧⌘. next to it.
- Iridis's other bindings already avoid all of these keys: no default uses F5–F11, F9,
  ⌘\, ⌃⌘Y or ⇧⌘Y. C-19 takes Shift+F6 (rename), which is not in either set.
- On macOS the function keys need Fn on laptop keyboards. Xcode users have that habit
  already. ⌃⌘Y needs no Fn.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. VS Code on Windows/Linux, Xcode on macOS, IntelliJ as a documented `keymap.txt`** | — | The keys most users know on each OS; F5 starts or continues | Native per OS | IntelliJ users add 8 lines |
| B. IntelliJ everywhere | — | Our UI copies IntelliJ, so the keys would match too | — | F7/F8 surprise VS Code users, the larger group among Elixir developers |
| C. VS Code everywhere | — | — | F-keys on a Mac feel foreign next to Xcode | — |

## Decision
- **A.** The keys are in `actions::debug_keys`:

  | Action | Windows/Linux | macOS |
  |---|---|---|
  | Continue | F5 | ⌃⌘Y |
  | Pause | F6 | — |
  | Stop | Shift+F5 | ⇧⌘. |
  | Step Over | F10 | F6 |
  | Step Into | F11 | F7 |
  | Step Out | Shift+F11 | F8 |
  | Run to Cursor | Ctrl+F10 | ⌃⌘C |
  | Toggle Breakpoint | F9 | ⌘\ |
  | Show Debug | Ctrl+Shift+D | ⇧⌘Y |

- F5 (⌃⌘Y) continues the selected process. When nothing is paused and no debug run is
  going, it starts Debug.
- Every action is also in the command palette with its key (the reachability test).
- The IntelliJ set is printed in the demo READMEs as `keymap.txt` lines. A test
  (`keymap::the_intellij_debugger_keymaps_parse`) parses them and checks that each names
  an action.

## How to overrule
Change the constants in `actions::debug_keys`. The palette labels follow them.
