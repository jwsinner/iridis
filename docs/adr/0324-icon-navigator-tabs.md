# 0324 — Navigator tabs become icons with tooltips, the active one's name beside them

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** C-09 GUI (CHANGES), C-11/C-12 GUI (PACKAGES); spec §3.1 (left navigator: Files, Application, Tests, Packages, Changes)

## Context
The navigator had four text tabs (FILES, APPLICATION, SEARCH, TESTS) in a 300 px column.
Spec §3.1 adds Packages and Changes. Six words in caps need ~390 px.

## Research
VS Code's activity bar: icons with tooltips, the view title shown in the side bar header.
JetBrains: tool-window stripe icons with names on hover. Lucide (ISC, already shipped via
gpui-kit-assets, ADR 0274) has `files`, `network`, `search`, `flask-conical`,
`git-compare`, `package`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. 28 px icon tabs with tooltips (shortcut included), active underlined, its name in caps next to them** | Two more small SVGs | Same element ids (`nav-files` …) | Fits 180 px; familiar | Icons must be learnt (tooltips help) |
| B. Text tabs that scroll | — | — | Hidden tabs | Truncation at 300 px |
| C. Activity bar column | — | New layout column | Like VS Code | Takes 40 px from the editor |

## Decision
Option A, with extras `Files` and `GitCompare` (plus `GitBranch`, `Package`, `FileDiff` for
the status bar, PACKAGES and the diff header) in `assets.rs`.

## Reasoning
1. **Performance.** Negligible.
2. **Developer experience.** Element ids and actions unchanged.
3. **UI polish.** All six fit at the minimum width.

## Consequences
Screenshot scripts that clicked tab labels must click the ids or coordinates.

## How to overrule
Restore the text labels in `Workspace::render_nav`.
