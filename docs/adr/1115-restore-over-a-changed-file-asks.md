# 1115 — Restored unsaved text never overwrites a file that changed since: it arrives as a conflict

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K1, under spec §13.0 · **Tickets:** hardening K1; VSC-17 (im1), ZED-14 (im2), VSC-26 (im1) · **Related:** ADRs 0123, 0152, 1075, 1110

## Context
After a crash, the recovery dialog offers each document's unsaved text (ADRs 0123, 0152,
and per instance since ADR 1075). Each snapshot records the disk stamp its session had read
(`Recovered::disk`). The dialog already said "the file changed on disk since" when the
file's stamp differs. Restore then put the text into a tab opened fresh from the *current*
file. That tab's stamp was the new file's, so Ctrl+S overwrote the other program's change
without asking: VSC-17, VS Code's hot-exit backup restored over a newer file. Restore also
replaced the whole text (`replace_all`), which put the cursor and scroll at the top.

## Research
- **VS Code** (VSC-17's sources). Restoring a backup used to skip the "file changed on disk"
  check. The fix restores the backup as dirty text over the model *loaded from disk*, so
  the next save goes through the usual conflict check ("The content of the file is newer").
- **IntelliJ.** It has no crash snapshots of unsaved text (documents autosave). Its Local
  History shows both sides.
- **What we have.** The changed-on-disk banner (Compare, Reload, Keep mine) and the save
  conflict prompt (Overwrite, Reload from Disk, Cancel) already handle "the file changed
  under unsaved edits" (ADR 0124, B-06).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Restore as unsaved text over the current file, with the document's stamp set to the snapshot's: the tab shows the changed-on-disk banner and a save asks** | Nothing extra | Reuses the conflict machinery | The user sees both (Compare) and chooses | None found |
| B. Refuse to restore when the file changed | — | Small | The user's text is held but not offered: they can't choose | Text stranded in the held folder |
| C. Merge the snapshot with the new file (three-way) | A merge per restore | Needs the base text, which the snapshot doesn't keep | Best when it works | Silent wrong merges |

## Decision
**A.**
- `Editors::apply_recovered` applies the snapshot as one undoable edit from the current
  file's text, using the reload's plan (ADR 1110). The cursor and scroll are kept, and Undo
  shows the file.
- If the snapshot's stamp differs from the file's (length or hash), the document's stamp
  becomes the snapshot's. A save then conflicts, and `tab.conflict` holds the current
  stamp, so the banner offers Compare (both texts), Reload and Keep mine.
- The notice reads "Restored unsaved changes to {name}; the file changed on disk since".
- **ZED-14** (unsaved work lost after an update): the snapshot format is versioned
  (`iridis-recovery 1`), and a reader test pins it.
  `ide-doc/tests/encodings.rs::a_snapshot_from_the_first_release_format_is_read` restores a
  hand-written v1 snapshot. A future format change has to keep that test passing or
  migrate.
- **VSC-26** (untitled buffers lost): Immune. Iridis has no untitled tabs (every tab is a
  file). The untitled snapshots `ide-doc` can write are kept, not offered (ADR 0152).

## Consequences
- The crash case `mid-edit-changed-on-disk`: unsaved text, kill, another program adds a
  line, restart, Restore.
  - The branch shows the banner and the notice, leaves the file untouched, and Keep mine
    plus Save writes the restored text.
  - On main it failed: "restored, with the changed-on-disk banner: not reached", with the
    notice "Restored unsaved changes to money.ex", no conflict, and a save that would have
    overwritten the change.
- Restoring without a change on disk is unchanged, apart from keeping the cursor and scroll
  and narrowing the undo step to what the snapshot changed.
