# 0123 — Recovery snapshots: one background writer, tick-driven schedule, plain files with xxh3

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-01, under spec §13.0 (lead agent reviews) · **Tickets:** B-01 (UX-02, G7), B-02, B-06

## Context
UX-02 and G7: unsaved text survives a crash of the IDE (or of anything it kills). Spec
§8.6: alpha persistence is plain files in the app-data directory. Tickets B-01: snapshots
are written off the input path with bounded work; a snapshot is version + content hash +
text; restoration after a simulated crash restores the unsaved text exactly.

## Research
- The rope is persistent (ADR 0120): a snapshot is an `Arc` clone (134 instructions
  measured for `Document::snapshot`, no allocation). While the writer still holds it, the
  next keystroke into a shared leaf copies that leaf's path once (~4 small allocations);
  the writer releases the rope before acknowledging, typically ~1–5 ms later.
- `std::sync::mpsc::sync_channel(n)` is a fixed array: `try_send` never allocates.
- Write cost for the 994 KB fixture: write + fsync ≈ 4 ms on the reference NVMe (floor
  measured in `benches/wall_doc.rs`: 4.07 ms); a full snapshot including the hash and
  rename measured 4.3 ms (quiet machine) — all on the writer thread.
- `std::hash::DefaultHasher` is not guaranteed stable across Rust releases; a snapshot
  written by one build and read by the next must verify. xxh3-64 (`xxhash-rust`, BSL-1.0,
  allowed by ADR 0021, already in the lock file) is a specified algorithm, ~30 GB/s.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One writer thread; the owner's `tick()` (1 s timer) queues a snapshot of each dirty document unchanged for `idle_ticks` (default 1) or dirty for `max_ticks` (default 10); one job in flight per document; temp file + fsync + rename; xxh3 of the text in a text header** | UI thread: O(1) per document per tick, no allocation; writer bounded to one job per document | Plain files a human can read; `recovery::scan` + `Recovered` for restore | At most ~2 s of typing lost after a pause, ≤ 10 s during non-stop typing | fsync per snapshot costs SSD writes (one per pause per dirty file) |
| B. Snapshot on every keystroke | Unbounded writer work | — | Loses nothing | Disk churn |
| C. Append-only journal of edits | Smallest writes | Replay logic, compaction, versioning | — | Corruption handling is harder |
| D. No fsync | Cheaper | — | — | Lost on power failure / OS crash |

## Decision
Option A. File `<app-data>/recovery/<16 hex key>.snap`, key = xxh3 of the path's
`as_encoded_bytes()` (or of pid + doc id + time for untitled buffers). Header lines:
`iridis-recovery 1`, `version`, `hash` (xxh3 of the text), `len`, `encoding`, `disk`
(the stamp the document had loaded or saved, to detect changes made after the crash),
`path` (UTF-8, or `path-hex`); blank line; the text bytes. Clean (saved or undone-to-
clean) documents get their snapshot deleted at the next tick; closing deletes it.
`DocStore::snapshot_all(timeout)` forces snapshots (quit with kept unsaved work, OS
shutdown notice). Torn or foreign files are reported by `scan` as `RecoveryError::Corrupt`
and never restored.

## Reasoning
1. **Performance.** Nothing on the input thread but an `Arc` clone and a non-blocking
   enqueue (asserted: `tick()` allocates nothing); the writer's work is bounded by the
   number of dirty documents per tick.
2. **Developer experience.** Plain text headers; the crash test
   (`tests/recovery.rs`) runs a child process that types, lets the snapshot land and
   aborts, then restores in a fresh store and checks the text byte for byte.
3. **UI polish.** Restore can tell whether the file changed since (`disk_changed`) and
   offer compare/keep instead of overwriting (G8).

## Consequences
- The GUI (B-02) owns the timer and calls `tick()`; it shows a restore prompt from
  `recovery::scan` at startup (ADR 0121 step 9).
- Snapshot of a 50 MB file costs the writer ~50 ms; still off the input path.

## How to overrule
Change `RecoveryPolicy` defaults (schedule) or the format version (`iridis-recovery 2`;
`scan` ignores unknown header keys within version 1).
