# 0325 — Files context menu: the file commands on the right-clicked entry

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** B-06 leftovers (Files context menu)

## Context
New File, New Folder, Rename and Delete existed as palette commands and F2/Delete keys on
the selected entry; there was no right-click menu.

## Research
gpui-component's `ContextMenuExt::context_menu` builds the menu only when it opens; the
test navigator (ADR 0271) uses it per row. A right mouse-down handler can select the row
first so the existing commands (which act on the selection) apply to it. GPUI has
`reveal_path` and `write_to_clipboard`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Per-row menu; right mouse-down selects; items emit `FileTreeEvent::Menu(cmd, path)`; the workspace runs the existing commands** | Builder runs on open only | Reuses the file ops | New File…, New Folder…, Rename…, Delete…, Reveal in File Manager, Copy Path, Copy Relative Path, Open Changes (changed files) | — |
| B. One menu on the list reading the selection | One element | Order of handlers matters | Same | Fragile |

## Decision
Option A.

## Reasoning
1. **Performance.** Nothing per frame beyond the wrapper element per visible row.
2. **Developer experience.** One command path for keys, palette and menu.
3. **UI polish.** Standard menu, git-aware.

## Consequences
None beyond the menu.

## How to overrule
Remove `.context_menu(..)` from `FileTree::render_rows`.
