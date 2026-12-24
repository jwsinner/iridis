# 1360 — A moved document's recovery snapshot follows it to the new path

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 1) · **Amends:** ADR 0123 · **Related:** ADRs 0152, 0544, 1252, 1282, 1331, 1361

## Context
A recovery snapshot records, besides the text, the document's path and the disk stamp it
was loaded or saved with (ADR 0123). `Document::set_path` changes the path when the file
under a tab moves: a rename in the file tree or by another program (the watcher's rename,
ADRs 1252 and 1282), a module rename that moves its file (ADR 0544), a parked tab coming
back after its folder moved (`move_tab`). It changed the path without a new version and
without touching the snapshot's state: `RecoveryState::queued` still held the current
version, so the ticks never wrote the snapshot again, and `written` still held it, so
`snapshot_all_by` (a system end) counted it as kept. The snapshot kept naming the old file.

After a crash (`kill -9`) or a system end, the next start's triage read the old path from
the snapshot: the old file was gone, so it offered the text as "the file was deleted since",
and Restore made the old file again instead of putting the text into the moved one. The
text was not lost, but it went to the wrong place, and a module move came back as two
files.

Verified on main (3fee10b): `ide-doc` `tests/recovery.rs::a_moved_document_snapshot_names_its_new_path`
failed with "snapshot path after move = Some(…/a.ex) (doc now at …/b.ex)";
crash case `rename-mid-edit` (main's driver build with only this batch's crash cases and
test hooks) failed with the findings below. **Verdict: confirmed** (older than batch AF).

## Decision
1. **A snapshot goes stale when what it records besides the text changes.** `set_path` to
   another path (and `set_disk_stamp` to another stamp, and a finished save, ADR 1361)
   clears `queued` and `written` (`RecoveryState::stale`). The next tick writes the
   snapshot again on its idle schedule (one tick, ADR 0123), and `snapshot_all_by` writes
   it at once.
2. **A write in flight when the snapshot went stale does not count.** It was taken with the
   old path; `on_ack` records `written` only when `queued` still names the acknowledged
   version, which `stale` cleared.
3. **The key stays.** The document keeps its snapshot file name (the old path's key): the new
   write replaces the old snapshot, so no stale copy is left for triage, and nothing else
   changes (triage reads the path from the header, not the name; a document opened later at
   the old path gets a key of its own, ADR 1189).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `set_path` marks the snapshot stale; the next tick rewrites it (chosen)** | One snapshot write per move of a dirty file; ticks unchanged (O(1), no allocation) | The text comes back for the file where it is | No "deleted since" for a file that moved | — |
| B. Write the snapshot at once from `set_path` | Same write, on the UI thread's call | Same | Same | `ide-doc`'s `Document` has no writer; the store would have to wrap every path change |
| C. A new key for the new path, delete the old file | One more delete | Same | Same | Two jobs to order; a crash between them leaves both or neither |
| D. Make triage follow renames (look for the text elsewhere) | A scan of the project at start | Guesswork | — | Wrong file for a common text |

## Tests
- `ide-doc` `tests/recovery.rs::a_moved_document_snapshot_names_its_new_path` (main: the
  snapshot named `a.ex`; now `b.ex`, one snapshot, `disk_changed` false: a rename keeps the
  file's stamp).
- Crash case `rename-mid-edit`: a tab with unsaved edits, its file renamed with Rename… (F2),
  then `kill -9`; the next start restores the text into the renamed file, Save writes it,
  and no old file is made. **Main:** "10 s after the rename the snapshot still named the old
  path; the text was restored for …/money.ex, not the renamed file; Restore and save made the
  old file again". **Now:** passes; the snapshot names the new path within a tick.
