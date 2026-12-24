# 1364 — A kept tab's text counts as kept only once the writer acknowledges it

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 5b) · **Amends:** ADRs 1180, 1331 · **Related:** ADRs 1147, 1332

## Context
Tabs kept after a Move to Trash (ADR 1180) keep their unsaved text in `held/` through
`DocStore::close_keeping`, a `Job::Keep` for the snapshot writer. The writer sent no
acknowledgement for it. The system end counted each such tab as kept when it was **queued**
(`parked::close_keeping` returned `true`), so its log line ("N unsaved file(s) kept for the
next start") counted texts that might never reach the disk (both `held/` and the fallback
unwritable, ADR 1147), while ADR 1331 counted only acknowledged writes for every other
document.

**Verdict: confirmed by reading** (main's `Editors::keep_for_system_end` added 1 per queued
keep; `Job::Keep` had no acknowledgement to count). The text itself was written when it
could be: only the count was wrong.

## Decision
1. The writer acknowledges a `Job::Keep` (`Ack::held`), written or not (`ok`).
2. `DocStore::held()` counts kept texts since the store was made: queued, written, failed
   (`ide_doc::Held`). `snapshot_all_by` waits for those still pending, within its deadline.
3. The system end counts as kept only the written ones; failed and still-pending ones are
   "not written in time". The writer is joined only when none is pending.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Acknowledge keeps; count acknowledged ones (chosen)** | One message per kept tab | The log is true | — | — |
| B. Write kept texts on the UI thread at a system end | Serial fsyncs on the thread that must quit | — | — | A hung disk hangs the UI |
| C. Leave the count | — | The log may say a text was kept that was not | — | Misleading diagnostics |

## Tests
- `ide-doc` `tests/recovery.rs::a_held_text_counts_only_once_written` (a kept text whose
  target and fallback cannot be written is counted as failed; `snapshot_all` waits for a
  pending one).
- `close_keeping_keeps_the_unsaved_text`, `a_kept_text_survives_an_unwritable_target` and
  the trash journeys pass unchanged.
