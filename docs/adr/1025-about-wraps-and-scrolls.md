# 1025 — The About / Performance dialog wraps long values and scrolls inside the window

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch E, under spec §13.0 · **Tickets:** hardening E · **Related:** ADRs 0711, the About / Performance dialog

## Context
At 1280×720 the dialog was taller than the window. Its last rows and its close control
could fall off-screen. Long values (the workspace index, the Elixir path) were cut at
the dialog's edge instead of wrapping. The labels mixed lower case ("window opened") with
Title Case (`he-about-720-before.png`).

Conventions:
- **Apple HIG:** a sheet must fit its window, and its content scrolls.
- **IntelliJ:** *About* is fixed-size and copyable. *Help | Diagnostic Tools* lists
  scroll.
- **VS Code:** *About* shows a native dialog with a Copy button.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. A fixed label column (176 px), values that wrap (`flex_1`, `min_w_0`), rows in a scroll area held to the window height less the dialog chrome** | every value readable at 1280×720; the title and close always visible | none; the rows are built when opened, not per frame |
| B. Truncate values with an ellipsis | short | the values are diagnostics: cut, they are useless |
| C. Fewer rows | short | loses the perf breakdown testers send back |

## Decision
A. Labels start with a capital (ADR 1022). `he-about-720-after.png`.

## How to overrule
Change `ABOUT_LABEL_W`, `ABOUT_CHROME_H` or `ABOUT_MIN_H` in `workspace.rs`.
