# 0517 — Generators UI: one view in the editor area, three entry points, everything off the UI thread, open tabs follow as one edit

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
The ticket names three entry points (palette, Files → New ▸ LiveView Resource…, the
Application view), U-01's tokens, footers that never scroll, and performance first: nothing
on the UI thread, and P-08's bulk-edit path for files open in editors.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. A modal dialog | — | Too small for a diff of 26 files | Cramped |
| B. Diff in the existing diff view, form in a dialog | — | Two places | — |
| **C. One "Generate" view in the editor area, like New Project (ADR 0487): form left, preview right (tabs Changes / Next Steps / Output), actions in a footer** | Worker for discovery, preview, diff, apply, undo and file reads | Everything in one place, Escape closes, Enter previews | IntelliJ-style |

## Decision
- **Entry points:** palette "Generate…", "Generate LiveView Resource…", "Generate
  Authentication…", "Generate Migration…", "Undo Last Generator"; the Files context menu's
  New ▸ (File…, Folder…, LiveView Resource…, Migration…, Other Generator…), which suggests
  the context from the folder (`lib/shop/catalog/` → `Catalog`) and picks the umbrella app
  holding it; a wand button in the Application view's header.
- **Layout:** generator tiles (each with its `mix` task), names, fields (name, type menu,
  the array/references/enum argument, unique, redact, remove), options with the flag each
  adds, the exact command; on the right an empty state, then a running state (stage,
  elapsed, the newest output lines, a prompt card), then the file list (include boxes,
  new/edited/removed icons, +/− counts, conflict badges; a click scrolls the diff) above one
  `Diff` of every file with sticky headers. Footer: Close · Preview; Close · Preview Again ·
  Apply N Files; Undo · New Preview · Done.
- **Off the UI thread:** the catalog (`discover`), the preview and its diff (`build`), the
  routes re-diff, apply, undo, and reading written files back.
- **Editors (P-08's path):** after Apply or Undo, each written file that is open in a clean
  tab is read on the worker; `Editors::adopt_written` replaces only the changed span
  (common prefix and suffix kept) as one editor edit, then marks the document clean against
  the file once the edit reached it, so the tab shows the change, keeps its cursor, and the
  editor's undo works too. Dirty tabs never reach this point (ADR 0516).
- Tokens only (`design::{space, size, radius, icon}`, palette colours, type scale); named
  consts for the view's own dimensions; no token-lint allowlist entry.

## Consequences
The view is owned by the workspace (it survives being hidden), so a preview keeps running
behind another view, and the last apply can be undone after it closes.
