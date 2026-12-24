# 1361 — A save in flight at a system end finishes into its document, and its snapshot is written again

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 2) · **Amends:** ADRs 1300 (decision 3), 1333 (decision 2) · **Related:** ADRs 0152, 1073, 1360, 1363, 1364

## Context
ADR 1333 writes a system end's snapshots before it settles the saves in flight, so that a
hung save cannot keep the text from being kept. A snapshot records the disk stamp the
document had (ADR 0123): with a save in flight that is the file *before* the save. The save
then changes the file. At the next start, triage compares the file with the snapshot's
stamp (`Recovered::disk_changed`), finds it changed, and the restore says "the file
changed on disk since" and opens the conflict banner (ADR 0152), though only Iridis's own
save changed it. A user who pressed Ctrl+S, kept typing and was logged out during the save
is told someone else changed the file.

It was worse than the review saw: `Editors::keep_for_system_end` took the document store
out of the editor (`mem::take`) and closed it before the settle, so the settle found no
document to record the finished save into (`store.get_mut` was `None`): nothing could
have rewritten the snapshot.

Verified on main (3fee10b): `ide-doc` `tests/recovery.rs::a_save_finished_after_the_snapshot_leaves_no_disk_change`
(the system end's order: snapshot, then the save finishes and is recorded, then snapshot
again) failed with "disk_changed after Iridis's own save: Some(true)"; crash case
`sigterm-mid-save` (main's driver build with this batch's test hooks: the save waits 4 s on
its thread) failed with "the next start said the file changed on disk since". **Verdict:
confirmed** (new in batch AF).

## Decision
1. **Snapshot first, as ADR 1333**: each window's session and snapshots by the shared
   deadline, then settings. The store now stays in the editor.
2. **Then the saves in flight finish into their documents** (`settle_saves_blocking`, as an
   ordinary Quit does), and **`Document::finish_save` marks the snapshot stale** (ADR 1360's
   `RecoveryState::stale`): its stamp changed.
3. **Then `Editors::finish_system_end` writes the stale snapshots again** with the saved
   file's stamp (`snapshot_all_by`), closes the documents that are clean now (their snapshots
   go), and closes the store. A document the save left clean has nothing to keep; one typed
   in during the save keeps the newer text with the right stamp.
4. **The second round's deadline** is the shared one, or 250 ms (`RESNAPSHOT`) after the
   saves finished when that is later: a save that took most of the 1.5 s must not leave its
   file looking changed. Everything stays inside the 4 s budget (ADR 1365): 1.5 s of
   snapshots, 0.5 s of settings, then the settle and 0.25 s.
5. Outside a system end the same staleness applies: a save that finishes with the document
   dirty (typed during the save) has its snapshot rewritten at the next tick; before, a crash
   after such a save offered the newer text with the old stamp.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Snapshot first; settle; rewrite only the stale snapshots (chosen)** | One fsynced snapshot per file whose save just finished (milliseconds) | A hung save still cannot keep the text from being kept | No false "changed on disk" | — |
| B. Settle first, then snapshot (the order before ADR 1333) | Same | A hung save holds every snapshot until the budget kills Iridis: text lost | — | Data loss (ADR 1333's reason) |
| C. At triage, compare the file with the snapshot's text or the save's result | Triage reads the file | Needs the save's stamp in the snapshot, which is written before the save ends | — | A new header field, and a guess when the save never finished |
| D. Leave it | — | — | A false warning after every logout during a save | Users learn to ignore the warning |

## Tests
- `ide-doc` `tests/recovery.rs::a_save_finished_after_the_snapshot_leaves_no_disk_change`
  (main: `disk_changed` true; now false, and the snapshot holds the newer text).
- Crash case `sigterm-mid-save`: Ctrl+S (the save held 4 s by `IRIDIS_JOURNEY_SLOW_SAVE_MS`,
  driver builds only), more typing, `SIGTERM`. **Main:** "the next start said the file
  changed on disk since (notice …), though only Iridis's own save changed it". **Now:** exit
  0 in 0.2 s, the file holds the saved text, the next start restores the newer text with no
  warning.
- Crash cases `sigterm-mid-edit`, `sigterm-many-dirty`, `mid-save` and every AC/AF case pass.
