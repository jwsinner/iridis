# 0547 — Refactoring UI: one Refactor view in the editor area; Shift+F6 and F2 rename, Ctrl/Cmd+. lists what applies at the cursor, an editor context menu with a Refactor submenu, palette commands; planning off the UI thread, newest wins

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-19, under spec §13.0 · **Tickets:** C-19 (design: U-01, ADR 0453)

## Context
The entry points the ticket asks for:
- an editor context menu "Refactor ▸";
- Shift+F6 for rename in the per-OS default bindings, which a test keeps reachable by
  keyboard;
- palette commands;
- a Ctrl/Cmd+. code-action style menu if it fits.

The rules: all analysis off the UI thread, `edit.input` must not regress, design tokens
throughout, actions in footers that never scroll. Other lanes (C-18) touch the editor,
workspace and actions files, so this work stays in `crates/ide-ui/src/refactor/` with small
entry points.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Inline rename in the editor (VS Code style) with a peek preview | Same engine | No room for options, conflicts or "may also be affected", and moves are hidden | Familiar, but the bar is IntelliJ's preview |
| **B. A Refactor view in the editor area (like Generate, ADR 0517): name field and options on top, summary, conflicts and notes, the file list, one diff, and a footer with Cancel and Apply N Files** | Plans on a worker 90 ms after typing pauses; newest wins (generation counter) | Every refactoring has the same shape: preview, Apply, Undo | Matches Generate; the design tokens; the footer never scrolls |

## Decision
- **Keys** (`actions.rs`, in every OS's default bindings):
  - **Shift+F6** in the workspace (IntelliJ's) and **F2** in the editor (VS Code's) run
    Rename Symbol…. F2 in Files still renames the file.
  - **Ctrl+.** (⌘. on macOS) runs Refactor This…, bound in both the workspace and editor
    contexts. In the editor it takes over gpui-component's "Show Code Actions" key;
    Iridis has no code-action provider, so that menu item was always disabled.
- **Refactor This…** opens the picker in a new mode, `PickerMode::Refactor`. It lists the
  seven refactorings, those that apply at the cursor or selection first. The rest are
  disabled with the reason ("No pipeline (|>) here", "Select statements or an
  expression"). `ide_refactor::available` works out what applies with one parse on a
  worker, and choosing a row dispatches the same action as the palette.
- **Context menu** (Elixir tabs): Rename…, Refactor This…, a "Refactor" submenu with the
  six restructurings and Undo Last Refactoring, then the editor's own items.
- **Palette:** Rename Symbol…, Refactor This…, Extract Function…, Extract Module
  Attribute…, Inline Variable, Introduce Alias, Convert Pipe to Nested Calls, Convert to
  Pipe, Undo Last Refactoring.
- **Opening.**
  - The workspace works out what is at the cursor (`target_at`) on a worker from the
    active buffer's rope (an O(1) clone), with the index's symbol table for imported calls.
  - If nothing applies, it says why in the status bar and does not open the view.
  - The view opens in the editor area as `Aux::Refactor`. The workspace owns the last
    apply, so Undo Last Refactoring works after the view is closed.
- **The view** (`refactor/mod.rs`):
  - **Header:** icon, title and subject.
  - **Form:** for renames, the name field holds the current name with the part to change
    selected (a module's last segment). Each kind has its own ticks.
  - **Body:**
    - Until the name differs there is an empty state: "Type the new name; the preview
      follows as you type". Meanwhile a throwaway plan warms the files it will read.
    - Then the summary ("62 files · 347 changes · 2 moved · 1 unsaved", and the time the
      preview took), then the Error and Warning banners.
    - Then "May Also Be Affected (n)", which is collapsible, each row opening the place,
      and never edited.
    - Then the file list (shared rows, ADR 0543, with "unsaved: Apply saves it"), then the
      diff.
  - **Footer:** what Apply will do or what stops it, Cancel, and Apply N Files. After
    Apply, the summary, Undo and Done.
  - **Keys:** Enter applies and Escape closes.
- **Threading.** Planning, diffing, apply, undo and file reads run on workers. The UI
  thread clones ropes, compares unsaved buffers at Apply (O(files)) and adopts written
  files into tabs (ADR 0544). Nothing runs per keystroke in the editor, so the keystroke
  path is untouched.

## Consequences
- The keyboard-reachability and palette-shortcut tests cover the new actions. The token
  lint passes with no allowlist entries.
- Logs: `refactor.open: … ms to the first frame` and `refactor.preview: <title>: … ms to the
  preview (files, edits, notes, conflicts; read, parsed; plan ms)` for every plan.
- Screenshots: `docs/demo/img/c19-*.png`.
