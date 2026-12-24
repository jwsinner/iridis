# 1204 — A reload whose read is older than the user's save is read again, never put in the buffer

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch S, under spec §13.0 · **Tickets:** hardening S (finding 3; review of batch Q) · **Amends:** ADR 1187

## Context
ADR 1187 made `apply_reload` keep a buffer that moved on since the read and is dirty. A
buffer that moved on and is *clean* was still replaced whole with the text read. That is
right when the user typed and undid (the buffer is back to its saved text, which is what the
read saw). It is wrong when the user typed **and saved** while the file was read: the read
holds the file from before the save (another program's write, which the disk check was
reloading), the buffer gets that older text, and the document is marked clean with that
file's stamp while the disk holds the user's saved text. The user sees text that is on disk
nowhere, and the next disk check or save works from the wrong stamp.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. When the version moved and the buffer is clean, compare the read's stamp (length and xxh3 hash) with the document's last disk stamp: equal, the buffer is the text read (apply as before); different, read again for the buffer as it is now** | A second read only in this rare case | Reuses `reload`; the comparison is the one the disk check already makes | The buffer always shows what is on disk | A user saving in a loop while a slow read runs re-reads until one read is not overtaken (each read is planned for the version it lands on) |
| B. Show the changed-on-disk banner | No read | Reuses the banner | A question when nothing is in conflict (the buffer is saved) | — |
| C. Compare modification times | — | — | — | Coarse or equal times on some file systems decide wrongly |

## Decision
**A.** In `apply_reload`, after the ADR 1187 check: if `!current` and the read's stamp is not
the document's disk stamp, log it and call `reload` (a fresh read and plan), and apply
nothing now.

The journey gate (`IRIDIS_JOURNEY_RELOAD_GATE`, driver builds only) now holds a reread after
it has read the file, and writes `<gate>.held` while it holds, so a journey can make the read
older than a save. Step 7 of `reload-keeps-undo` works the same with it.

## Tests
`reload-keeps-undo` step 9: the harness holds rereads; another program writes the file (the
disk check's reread reads it and holds), then writes the old text back; the user types and
saves; the gate opens. The buffer must be the saved file, clean. On the build with the gate
change but without this fix it failed: the buffer showed the other program's line, clean (see
`docs/progress.md`, batch S).

## How to overrule
Remove the `!current` stamp check: the older read replaces the buffer again.
