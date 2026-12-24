# 1333 — A system end's snapshots share one deadline, and are written before saves in flight are settled

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AF, under spec §13.0 · **Tickets:** hardening AF (independent review of batch AC, finding 4) · **Amends:** ADR 1300 (decision 3) · **Related:** ADRs 1331, 1332

## Context
ADR 1300 gave the recovery snapshots 1.5 s of the 4 s budget, but:

- the 1.5 s was **per window**, and `snapshot_all` could wait **twice** it: once for writes
  already in flight, then again for the ones it queued;
- each window first ran `settle_saves_blocking`, which waits, unbounded, for a save in
  flight. A save hung on a slow disk or a network mount in the first window held up every
  window's snapshots until the 4 s budget's `_exit`, so nothing was kept.

Measured on main (d0ffff7): `ide-doc` test `snapshot_all_waits_at_most_its_timeout` (Unix: a
write in flight hangs on a FIFO) failed with "snapshot_all(500ms) took 1.000299887s".
**Verdict: confirmed** for the double wait; **plausible, by reading,** for the settle (a
hung save cannot be made in a test without hooks the save path does not have; Iridis has one
window, so the per-window part is latent, ADR 1332).

## Decision
1. **One deadline**: `system_end::on_quit` takes `t0 + 1.5 s` once and passes it to every
   window; `DocStore::snapshot_all_by(deadline)` waits once, until then (ADR 1331).
2. **The order is now**: each window's session and place, then its snapshots; then the
   recovery folder released (ADR 1332) and settings written (500 ms); **then** each window's
   saves in flight are settled. A save in flight no longer stands between the text and its
   snapshot. Its file still gets a snapshot (the document is dirty until the save is
   recorded); at the next start, triage drops a snapshot whose text is the file's (ADR 0152),
   and offers it if the save never finished.
3. **An ordinary Quit is unchanged**: `confirm_close` settles saves first, as before, and
   the system-end hook returns at once for it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One deadline; snapshots before the settle (chosen)** | The snapshots wait at most 1.5 s in all; nothing else changes | A hung save cannot lose the text; a finished one leaves nothing to offer | — | The log may count a file saved during the end as kept |
| B. Bound the settle (run it on a thread, wait with a timeout) | Same | Same text kept | — | A second writer racing the background save of the same file; more threads at exit |
| C. Skip the settle at a system end | — | — | — | Exits while a save writes its temporary file: a stray `.iridis-…` file, the save lost (the snapshot still has the text) |
| D. Leave it | Up to 3 s of snapshots per window | A hung save loses every window's newest text | — | Data loss |

## Tests
- `ide-doc` `tests/recovery.rs::snapshot_all_waits_at_most_its_timeout` (main: 1.0 s for a
  500 ms timeout; now about 0.5 s).
- Crash cases `sigterm-mid-edit` (a settings write waiting 300 ms for the lock, then the
  snapshots, the session and the settings checked) and the batch AF cases pass.
- `mid-save` (a kill during a save) passes unchanged.

## Measurements
See the progress entry of 2026-12-24 (batch AF): `SIGTERM` to exit in `sigterm-mid-edit`
and an ordinary Quit in `phoenix-orphans`, paired and alternating with main.
