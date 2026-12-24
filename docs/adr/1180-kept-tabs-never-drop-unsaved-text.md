# 1180 — Tabs kept after Move to Trash never drop unsaved text: it is held for recovery when their Undo ends or Iridis quits

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 1) · **Related:** ADRs 0123, 1075, 1092, 1093, 1181

## Context
Moving a file (or a folder) to the Trash, or a Git Discard that trashes untracked work,
closes its tabs and keeps them, unsaved text included, for Undo (ADR 1092). An independent
review found three ways that text was dropped without asking:

- **Quit.** The quit prompt counted only open tabs. With the only unsaved text in a kept tab,
  Iridis quit without a question, and `Editors::shutdown` closed the kept document, which
  deletes its recovery snapshot. Nothing was offered at the next start.
- **The Undo window.** After 10 minutes, or 20 newer deletes, `discard_parked` closed the
  kept documents "as closing a tab without saving would", again deleting the snapshots.
- **Git Discard.** The guard "save or undo them before discarding" compared whole paths. A
  dirty `new/a.ex` did not stop the Discard of the untracked folder `new/`, whose tabs were
  then kept, and so fell into the two cases above.

## Research
- **VS Code** closes the editors of a deleted file but keeps a dirty one open, marked
  deleted. Its hot exit keeps unsaved text across a quit without asking.
- **IntelliJ** keeps no unsaved text after a file is deleted: a delete with unsaved changes
  asks first (Safe Delete). Its documents autosave, so a quit loses nothing.
- **Our recovery folder** already holds text whose owner is gone (`held/`, ADR 1075), offers
  it at the next start and through **Restore Unsaved Changes…**, and since ADR 1181 never
  replaces a held text with another.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. When a kept tab closes for good (its Undo ends, or Iridis quits), a dirty one's text is written to a snapshot of its own in `held/`; the quit prompt counts kept tabs when it asks; the Discard guard covers a folder's files** | One snapshot write per kept dirty document, on the snapshot thread | Reuses the recovery folder and dialog | The text is offered, with "the file was deleted since" | A recovery offer at the next start for text the user may not want: one click on Discard |
| B. Keep dirty tabs parked for the whole session, and ask at quit | Memory held for hours | A new prompt case | A question at quit for files the user deleted | The prompt can't save them (saving would recreate the file) |
| C. Ask "Discard unsaved changes?" before Move to Trash | — | — | A dialog for an action that is undoable (ADR 1092 chose none) | Habitual clicking through |
| D. At expiry, reopen the tab marked deleted | — | — | Tabs reappear unbidden after 10 minutes | — |

## Decision
**A.**
- `ide_doc::DocStore::close_keeping(id, to)` closes a document; if it is dirty, its latest text
  is written as a snapshot to `to` on the snapshot thread (after any snapshot queued), and its
  own snapshot is deleted once that write succeeded. A clean document closes as before.
- `recovery::kept_path()` names `held/kept-<pid>-<ms>-<n>.snap`: unique, so a later
  document of the same path never writes over it.
- **When the Undo window ends** (`discard_parked`), a dirty kept document closes with
  `close_keeping`, and the status bar says "Kept the unsaved changes to money.ex: Restore
  Unsaved Changes… brings them back". The command and the next start offer it ("the file was
  deleted since"), and Restore opens it in a tab marked deleted; a save recreates the file.
- **At quit** (`Editors::shutdown`) the same, for every dirty kept document, whatever the
  answer to the quit prompt: kept tabs are never saved (that would bring the file back), and
  never dropped.
- **The quit prompt** counts kept tabs with unsaved text when it asks about open tabs
  ("You have 2 unsaved files."), and its detail says "money.ex was moved to the Trash: its
  unsaved text is kept and offered when Iridis next starts." When only kept tabs have
  unsaved text, nothing is lost by quitting, so nothing is asked.
- **Git Discard** refuses while any open file at or under a discarded path has unsaved edits
  (`Editors::dirty_tab_under`), naming that file.

## Tests
- `crates/ide-doc/tests/recovery.rs::close_keeping_keeps_the_unsaved_text`: the latest text
  is kept at the given file, a later document of the same path does not touch it, its own
  snapshot is gone, a clean document leaves nothing.
- The GUI journey `trash-undo`, steps 6 and 7. With main's code each failed:
  - step 6, a 4 s Undo window (`IRIDIS_JOURNEY_UNDO_WINDOW_SECS`, driver builds only): "the
    Undo window ended and the unsaved text was dropped (held: 0, notice "Moved money.ex to
    the Trash")";
  - step 7, a quit right after the delete: "after quitting with a kept tab's unsaved text,
    the next start offered nothing".
- `editor/git_marks.rs::files_under_a_discarded_folder_count`. With main's whole-path
  comparison: "assertion failed: is_under("/p/new/a.ex", "/p/new")".
