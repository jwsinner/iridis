# 1021 — The Debug tab gets its own dock height: 40 % of the window, at least the shared dock height

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch E, under spec §13.0 · **Tickets:** DBG-06, hardening E · **Related:** ADRs 0711, the design tokens (`size::DOCK`, `DOCK_RANGE`)

## Context
The bottom dock is one split, 220 px tall, shared by every tab. When the debugger
stopped at 1440×900, the Variables pane showed two of a four-stage pipeline's rows, and
the call stack showed half its frames (`docs/demo/img/he-variables-before.png`). At
1280×720 the idle Debug view's empty state was clipped at the top, and its button touched
the status bar (`he-debug-idle-720-before.png`). The Debug tab has three columns of
lists. The other tabs have one list, and 220 px suits them.

Conventions:
- **IntelliJ:** every tool window keeps its own size. The Debug window opens taller
  than Run.
- **Xcode:** the debug area has its own height, separate from the other panes.
- **Zed:** each dock panel has its own default size.
- **VS Code:** one panel height for every tab. Users resize by hand.

## Alternatives

| Option | Developer experience | Perf | Risk |
|---|---|---|---|
| **A. A second split, used only while the Debug tab shows, 40 % of the window height, held between `size::DOCK` and `DOCK_RANGE.end`, its drag kept apart** | Variables shows all four rows at 1440×900; Debug idle fits at 1280×720; the other tabs stay as they were | one more state entity; layout cost unchanged | switching tabs changes the editor's height (IntelliJ does the same) |
| B. Make the shared dock taller | simple | none | every tab loses editor lines for the sake of one |
| C. Shrink the Debug rows | no layout change | none | 22 px rows are the design token; denser text is harder to read |

## Decision
A. `DEBUG_DOCK_SHARE` = 0.4. The Debug split has its own `ResizableState`, so a drag
there does not change the other tabs' height. Proof:
- `he-variables-after.png` (1440×900): four stage rows and the whole call stack.
- `he-debug-idle-720-after.png` (1280×720): the empty state fits.

## How to overrule
Change `DEBUG_DOCK_SHARE`, or use the shared split for Debug again in `workspace.rs`.
