# 1092 — Move to Trash asks nothing and offers Undo; Ctrl/Cmd+Z in Files; tabs kept for the last 20 deletes or 10 minutes

**Status:** accepted; amended by ADRs 1180 (a kept tab's unsaved text is held for recovery when its window ends or at quit) and 1182 (a failed Undo stays undoable)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch J, under spec §13.0 · **Tickets:** hardening J, JB-06 · **Related:** ADRs 0372, 1020, 1090, 1093

## Context
With deletes going to the trash (ADR 1090), we need to decide how the Files view works:
- whether a delete still asks first;
- how Undo is reached, and how Ctrl/Cmd+Z in Files is kept apart from the editor's;
- what happens to open tabs of a deleted file, and how long Undo keeps them;
- what happens when the original path is taken again, and when there is no trash.

## Research
- **Finder:** ⌘⌫ asks nothing; Edit → Undo Move / ⌘Z puts the item back while Finder is
  frontmost. **Explorer:** Del asks nothing (Windows 10+ default); Ctrl+Z undoes it.
  **GNOME Files:** Delete asks nothing and shows an "Undo" toast for a few seconds.
- **VS Code:** asks by default (`explorer.confirmDelete`, with "Do not ask me again").
  Explorer undo and editor undo are separate stacks, picked by focus. The undo is tied to
  the session.
- **Zed:** the project panel's undo restores a trashed item from the system trash.
  Permanent delete isn't tracked.
- **Open tabs:** VS Code closes the tab of a file deleted from the explorer, and its Undo
  re-creates the file. Our old behaviour kept the tab, marked "deleted on disk; saving
  recreates it". That isn't what a user asking for a delete expects, and an Undo then has
  two copies to reconcile.
- **Window for Undo:** Finder's undo lasts until the next undoable action; Explorer's
  keeps a deep stack for the session; GNOME's toast lasts a few seconds, but Ctrl+Z works
  for the session. The kept tabs are memory: a few documents' ropes and their undo
  histories.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. No dialog; notice "Moved x to the Trash · Undo"; Undo by Ctrl/Cmd+Z in Files, Edit → Undo there (macOS), the notice, or the palette; tabs closed and kept; last 20 deletes, each 10 minutes** | No dialog round trip; bounded memory (≤ 20 entries) | Same keys as Finder and Explorer | One keystroke, one notice | Kept buffers vanish after 10 min (the file stays in the trash) |
| B. Keep the confirmation dialog, trash after it | One more step for a reversible action | Familiar from VS Code | A dialog for something Undo takes back | Habit trains people to click through |
| C. Unbounded undo for the session | Memory grows with deletes | Simple | Like A | Kept buffers of a big folder held for hours |

## Decision
**A.**
- **Move to Trash** (Del in Files, ⌘⌫ on macOS, the tree menu's **Move to Trash**, the
  palette's **Move to Trash**) asks nothing. The status bar says "Moved user.ex to the
  Trash" (Recycle Bin on Windows), followed by an accent-coloured **Undo** for 10 s.
- **Delete Permanently…** (Shift+Del in Files, ⌥⌘⌫ on macOS as in Finder, menu, palette)
  keeps the old dialog, with counts, titled "Delete Permanently" and saying "This cannot
  be undone." The same dialog opens when an item can't go to the trash, saying why first
  ("It cannot go to the Trash: this drive has no trash, …"). Nothing has changed until the
  user confirms.
- **Undo** puts back the newest delete. It is reached by:
  - **Ctrl/Cmd+Z, bound in the `FileTree` key context only.** The editor's Ctrl/Cmd+Z is
    gpui-kit's input binding in its own context, so neither reaches the other. A test
    checks that no binding outside `FileTree` takes the key;
  - Edit → Undo on macOS while Files has focus (the tree handles `input::Undo`);
  - the notice's Undo;
  - the palette's **Undo Move to Trash**.

  "Nothing to undo in Files" when the stack is empty.
- **Tabs.** Deleting a file closes its tab; deleting a folder closes the tabs of the files
  under it. Each tab is kept whole (`Editors::park_under`): its document (text, unsaved
  changes, recovery snapshot) and its editor (undo history, cursor, folds). It leaves every
  group and is closed in Expert. Undo restores the item first, then reopens the tabs in the
  focused group, the active one active again. Their disk stamps match the restored file
  (a rename keeps its mtime and length), so the watcher's event reads as unchanged, not as
  an external change. The journey checks this.
- **Focus.** Closing or reopening a tab would focus an editor, where the next Ctrl/Cmd+Z
  means text undo. If Files had the keyboard, it keeps it.
- **Occupied path.** A prompt: "user.ex exists again". **Keep Both** restores it as
  "user (restored).ex". **Replace** moves what is there now to the trash first, as its own
  undoable delete, with its tabs kept. **Cancel** keeps the delete undoable.
- **Emptied trash.** "user.ex is no longer in the Trash". Its kept tabs come back with
  their text, marked deleted on disk (saving recreates the file), so unsaved text is never
  dropped.
- **Bound.** The **last 20 deletes**, each for **10 minutes**. When an entry falls off,
  its kept tabs are closed, as closing them without saving would. The items stay in the
  system trash. At quit, kept documents close with the store, so the in-app Undo ends with
  the session, as in VS Code.
- **Session and watcher.** The session drops a closed tab and gets it back after Undo
  (`SessionChanged`). The tree, index, Problems and git status follow the watcher's delete
  and create events, as for any other change. The folder is also refreshed at once, as
  rename does.

## Consequences
- `crates/ide-ui/src/workspace_trash.rs` (flow, bounded `UndoStack`),
  `editor/parked.rs` (kept tabs), and the status bar's notice action (`StatusEvent::NoticeAction`).
- The journey probe shows `parked` tabs, `trash_undoable`, `tree_files`, `focus: "files"`
  and the active tab's `deleted_on_disk` and `conflict`.
- Tests:
  - `undo_in_files_and_undo_in_the_editor_never_cross` (bindings);
  - the undo stack's bound and order;
  - the messages;
  - kept tabs following a restore beside;
  - the `trash-undo` GUI journey.
- Not done: Redo of an Undo; selecting the restored item in the tree (the next snapshot
  shows it, unselected).
