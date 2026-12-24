# 1362 — A failed snapshot of an older version does not stop the current version from being written

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 5a) · **Amends:** ADR 1331 (decision 2) · **Related:** ADRs 1332, 1333

## Context
`DocStore::snapshot_all_by` (ADR 1331) does not try again a write that failed within the
call: a folder that cannot be written will not be writable a millisecond later, and the
deadline is short. It recorded the failure per *document*. A tick's write of an older
version that failed just before the system end (the folder briefly unwritable, a full disk
that was freed) then kept the document's *current* version from ever being queued: the
system end logged it as not written, and the next start offered the older snapshot, or
nothing.

Verified on main (3fee10b): `ide-doc` `tests/recovery.rs::snapshot_all_retries_at_the_current_version_after_an_older_write_failed`
failed: `snapshot_all` returned false and the snapshot still held the first text; the current text was never written. **Verdict: confirmed.**

## Decision
Failures are recorded per (document, version). A failed write of the current version is
still not tried again within the call (ADR 1331); one of an older version does not stop the
current version from being queued.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Failures per (document, version) (chosen)** | At most one more write per document | The current text gets its try | — | — |
| B. Retry every failure until the deadline | Repeated failing writes until the deadline | — | — | Burns the shared deadline on a folder that cannot be written |
| C. Leave it | — | The newest text not kept after a transient failure | — | Data loss |

## Tests
- `ide-doc` `tests/recovery.rs::snapshot_all_retries_at_the_current_version_after_an_older_write_failed`
  (main: not written; now written, `snapshot_all` true).
- `snapshot_all_reports_a_write_that_failed` (ADR 1332) passes unchanged.
