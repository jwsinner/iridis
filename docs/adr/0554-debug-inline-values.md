# 0554 — Inline values as end-of-line inlay hints for the top frame

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 · **Related:** ADR 0553, E-02 (inlay hints)

## Context
The ticket asks for inline values at line ends for the top frame, as IntelliJ shows them
("Show values inline").

## Research
- IntelliJ shows each variable's value after the line where it was last assigned or used,
  up to the execution line, in a muted colour. VS Code's inline values do the same through
  `InlineValuesProvider`.
- The vendored editor draws LSP inlay hints from an `InlayHintProvider` per tab
  (`state.lsp_mut().inlay_hint_provider`). These are already virtualised to the visible
  range and refetched with `refresh`.
- The stop carries the top frame's variables with their previews. The source text is in
  the tab, so no VM call is needed.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `InlineValues` inlay provider: each variable once, on the last line before the execution line that names it** | One text scan per stop; hints for visible lines only | No editor change | Matches IntelliJ | A name in a string or comment must not count |
| B. Decorations with text | Needs a new editor decoration kind | Vendored change | — | — |
| C. Every line that names the variable | Same | Same | Noisy | — |

## Decision
- **A.**
  - `debug_ui::inline::hints` scans from the stopped function's head (the nearest
    `def`/`defp`/`defmacro`/`fn`) to the execution line.
  - It skips strings, comments, atoms, field accesses (`.name`) and keyword keys
    (`products:`).
  - Each variable is placed on the last line that names it. At most 4 values go on a
    line, each up to 60 characters before `…`.
  - `InlineValues` answers the editor's inlay request at line ends, in UTF-16 columns,
    with a leading pad.
- The hints follow the selected process, top frame only. They are cleared when it
  resumes or another frame is selected. Other tabs' hints are cleared.

## How to overrule
Pick C by dropping the "last line" rule in `hints`.
