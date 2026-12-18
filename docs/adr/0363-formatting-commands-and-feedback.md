# 0363 — Formatting commands, keys and feedback

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-07, under spec §13.0 · **Tickets:** C-07

## Decision
- **Format Document**: Shift+Alt+F (VS Code's default on Windows and Linux; the macOS
  binding is Shift+Option+F, the same key spec). **Format Selection**: Ctrl+K Ctrl+F
  (Cmd+K Cmd+F on macOS), VS Code's chord. Both in the command palette, with **Toggle
  Format on Save** and **Show Formatter Output**. Files: `.ex`, `.exs`, `.heex`.
- Commands from the palette give the editor its focus back (as the editor commands do).
- **Feedback in the status bar**, one line: "Formatted the file (6 changes, Expert)",
  "Formatted the selection (1 change, mix format)", "x.ex is already formatted (Expert)",
  "Not formatted: Syntax error on line 2: missing terminator: ) (Show Formatter Output)",
  "Not formatted: Trust this folder to run project code". The route is named so a user can
  tell why two runs differ (ADR 0360's plugin caveat).
- **Show Formatter Output** opens a dialog with the last failure's full output (stderr or
  Expert's error) in the mono font, scrollable.
- **Log line** per applied format: `format <path>: <route> in X ms (IDE Y ms: plan P ms,
  editor E ms), N hunk(s), L line(s) compared`, the in-app evidence for `format.time`
  (ADR 0364).

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. VS Code keys, status-bar notices, output dialog (chosen)** | — | Familiar keys; failure details one command away | No modal on failure |
| B. Ctrl+Alt+L (JetBrains) | — | Conflicts with screen lock on many Linux desktops | — |
| C. Dialog on every failure | — | Interrupts typing, worst on save | Modal noise |

## How to overrule
Bindings in `crates/ide-ui/src/actions.rs`; messages in `workspace_format.rs`.
