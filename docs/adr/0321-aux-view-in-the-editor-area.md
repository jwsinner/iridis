# 0321 — Diffs and package pages replace the editor area (an "aux" view), rendered by gpui-component's `Diff`

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** C-09 GUI step 10 (diff view), B-06 (compare with disk), C-11/C-12 GUI (package detail and preview)

## Context
Three features need a large read-only surface next to the navigator: a file's git diff,
the "changed on disk" compare of an edited buffer, and a Hex package page with its
`mix.exs` preview. The editor area is owned by `Editors`, whose tabs are documents in the
`DocStore` (save, recovery, LSP, session).

## Research
- Making diffs editor tabs means a non-document tab kind through every `Tab` code path
  (save, dirty, recovery, LSP sync, session, breadcrumbs).
- gpui-component 1.0.0 (Apache-2.0, already the app's widget set) has `diff::{DiffFile,
  DiffState, Diff}`: parses a unified patch, split and unified modes, virtualized rows,
  syntax highlighting on its own background thread, line click callbacks.
- ide-git's `FileDiff` (histogram, 3 lines of context) produces the unified text
  (`to_unified`) — the same text "Copy as Patch" copies.
- VS Code and JetBrains open diffs as editor tabs; Zed (GPL, not read) as well. A modal
  overlay hides the code the user is comparing against.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `Workspace::aux: Option<Aux>` shown in place of the editors (header with title, actions, close; Escape closes), content entity per kind** | Nothing when unused; the diff is computed and parsed off the UI thread | One enum, no change to `Editors` | Full width, editors come back unchanged | One aux view at a time |
| B. Diff tabs inside `Editors` | Same | A second tab kind through every tab path | Tabs persist side by side | Large change to the most-used module |
| C. Dialog overlay | Same | Simple | Cramped; hides the editor | Not virtualized in a dialog body |

## Decision
Option A. `Aux::{Diff, Package}`; `open_file` and folder changes close it. `DiffView`
(`diff_view.rs`): kinds Unstaged (index → buffer if open, else working tree), Staged
(`HEAD` → index), DiskConflict (file on disk → buffer, with Reload from Disk / Keep Mine);
Split by default with a Unified toggle; `+a −d`; binary → "Binary files differ"; Copy as
Patch; Open File; clicking a new-side line opens the file there. `Computed::from_diff`
runs on the background executor (diff, unified text, `DiffFile::parse`).

## Reasoning
1. **Performance.** No cost until opened; parsing and highlighting are off the UI thread;
   the list is virtualized.
2. **Developer experience.** Editors untouched; each aux kind is its own entity.
3. **UI polish.** The diff gets the whole editor area; Escape returns to the code.

## Consequences
- Only one diff/package view at a time; opening a file closes it.
- A later "diff tabs" design can reuse `DiffView` as tab content.

## How to overrule
Move `DiffView` into `Editors` as a tab kind (B), or show it in `window.open_dialog` (C).
