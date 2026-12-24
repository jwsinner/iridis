# 1363 — A system end closes clean documents without waiting on the snapshot writer's queue

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 4, the writer's queue) · **Related:** ADRs 0123, 1331, 1361, 1365

## Context
`DocStore::close` queues the delete of a document's snapshot with a blocking `send`: when
the writer's 16-job queue is full it waits for room. The writer drains it unless it is stuck
(a snapshot write on a hung disk or a stuck network home folder). A system end closed every
clean document this way **before** it wrote any snapshot: with the writer stuck and the
queue full, the UI thread waited there, and neither the dirty files' snapshots, the settings
nor the session were written; only the 4 s budget (signals only, before ADR 1365) ended it.

**Verdict: plausible, by reading** (the review's finding 4 names `store.rs`'s `w.send`).
Reproduced in `ide-doc`: `close_without_waiting_does_not_wait_for_a_stuck_writer` (a write
hung on a FIFO, 40 clean documents with snapshots) closes in well under a second; `close`
there would wait for the FIFO.

## Decision
1. `DocStore::close_without_waiting(id)`: as `close`, but the delete is queued only if there
   is room; otherwise it is skipped. A clean document's snapshot left behind holds text the
   next start's triage compares with the file (ADR 0152): the same text is dropped; an older
   unsaved text is offered, never lost.
2. A system end closes clean documents **after** the snapshots (in `finish_system_end`, ADR
   1361), with `close_without_waiting`.
3. Kept tabs' texts (`close_keeping`, ADR 1180) still wait for room: they are the text's only
   copy. Their wait, and any other, is bounded by the budget (ADR 1365).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Clean documents close after the snapshots, never waiting (chosen)** | No wait on the UI thread | Dirty text and settings are written first | — | A stale snapshot may be offered once at the next start |
| B. Leave the deletes blocking; rely on the budget | — | A stuck writer stops everything after it, settings included | — | Settings lost |
| C. A larger queue | Memory per queued rope | Moves the limit | — | Still a limit |

## Tests
- `ide-doc` `tests/recovery.rs::close_without_waiting_does_not_wait_for_a_stuck_writer`.
- Crash cases `sigterm-mid-edit`, `sigterm-many-dirty` and every AC/AF case pass (clean
  documents' snapshots go, the folder is released).
