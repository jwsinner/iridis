# 1331 — `snapshot_all` writes every dirty document, however many, and counts what it wrote

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AF, under spec §13.0 · **Tickets:** hardening AF (independent review of batch AC, finding 2) · **Amends:** ADRs 0123, 1300 · **Related:** ADRs 1332, 1333

## Context
`DocStore::snapshot_all` (ide-doc) set the snapshot schedule to "now", ran one `tick()` and
waited for the writes in flight. A tick queues writes with `try_send` into the writer's
bounded queue (16 jobs, ADR 0123) and leaves what does not fit for the next tick. At a system
end (ADR 1300, its first production use) there is no next tick: with more than 16 dirty
files (a project-wide replace, a rename across a project) the rest were never written, and
`snapshot_all` returned `true`, because it only waited for the writes it had queued. The log
said every file was kept.

Measured on main (d0ffff7): `ide-doc` test `snapshot_all_writes_every_dirty_document_past_
the_queue` (40 dirty documents) failed with "snapshot_all said true; 16 of 40 on disk";
crash case `sigterm-many-dirty` (a Find in Project replace changes 40 open files, then
`SIGTERM`) failed with "17 of 40 unsaved files kept for the next start; the next start
offered 17 of 40 files".

## Decision
1. **`DocStore::snapshot_all_by(deadline)`** loops until every dirty document's current
   version is acknowledged as written, or the deadline: it queues as many writes as the
   queue takes, waits for an acknowledgement, and queues more as the writer drains. The
   writer and its queue are unchanged (the ticks stay O(1) per document and never block).
2. **Only acknowledged writes count.** Each document records the version the writer last
   acknowledged as written (`RecoveryState::written`, cleared when the snapshot is deleted).
   `snapshot_all_by` returns `Snapshots { dirty, written }`; a write that fails is not
   tried again within the call, and is not counted (ADR 1332).
3. `snapshot_all(timeout)` keeps its signature (tests and benches use it): `true` only when
   every dirty document's text is on disk.
4. **The system end logs the real count**: "40 unsaved file(s) kept for the next start", or
   "(N not written in time)".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Loop on acknowledgements until done or the deadline (chosen)** | 40 snapshots in 418 ms under load 10+ (each fsynced); nothing changes for ticks | Every file kept, and the log says how many | — | — |
| B. A blocking `send` on this path | Same | Same | — | Blocks past the deadline when the writer hangs (a hung disk): the budget's `_exit` then cuts the settings write too |
| C. A bigger queue | — | Moves the limit | — | Memory per queued rope; still a limit |
| D. Write the snapshots on the UI thread at a system end | Serial, on the thread that also has to quit | — | — | A hung disk hangs the UI thread with no bound but the budget |

## Tests
- `ide-doc` `tests/recovery.rs::snapshot_all_writes_every_dirty_document_past_the_queue`
  (main: "16 of 40 on disk"; now 40).
- Crash case `sigterm-many-dirty` (main: 17 of 40; now "40 unsaved file(s) kept", all 40
  offered at the next start, the project unchanged).
- Every other `ide-doc` test using `snapshot_all` and `flush_recovery` passes unchanged.
