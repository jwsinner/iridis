# 0072 — Cold index pipeline: walk overlapped with scanning, parallel shard merge

**Status:** accepted (supersedes the concurrency part of 0010)  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-10b

## Context
With tree-sitter (ADR 0010) the cold index was 99% parsing, so a simple design sufficed: walk
and sort all paths, sort files by size (a stat each), parse on a fixed pool, then merge the
per-worker shard tables serially (re-intern names, sort rows). With the scanner (ADR 0070)
the parse phase fell from ~170 ms to ~3 ms on the stdlib, and the other phases became the
cost: walk 1.35 ms, serial merge 1.55 ms (names 1.15 ms), out of 6.5 ms total against a
1.03 ms floor. tickets §3.4 allows parallelism only where the floor analysis shows CPU-bound
work: the scan is (22.9 ms single-thread vs 0.41 ms to read every byte on 16 threads); the
walk is a syscall-bound dependency chain.

## Research
Measured on the stdlib (567 files, 17,454 rows, 12,926 unique names; i7-11850H, 16 threads):

- Walk: a raw `read_dir` walk costs 0.63 ms; the old `list_sources` (collect + global path
  sort) 1.35 ms; a depth-first walk with per-directory sorted entries (which is `Path` order,
  so no global sort) 0.70 ms.
- Merge: serial merge 1.55 ms. Parallel merge with `std::sync::Barrier`: assembly 0.3 ms but
  wake-ups through the barrier's mutex convoyed (~0.3 ms per barrier, measured by
  per-worker timestamps). A spin-then-yield barrier removed the convoy but issued ~3,000
  `sched_yield` calls per index while early workers waited for the last one (counted).
- Partitioning rows by *name* quantiles left two workers with 2× the rows (a few modules own
  most rows); cutting row ranges from a sample of the rows' own module keys balanced them.
- Final assembly (re-inserting 13k names into one hash table) took 0.23 ms serially; writing
  each partition's arena chunk and hash slots in parallel (atomic compare-exchange into a
  table sized from the pre-dedup upper bound) leaves ~0.06 ms of concatenation.
- Overlap: starting workers while the walk runs cut 5.0 → 4.3 ms; workers are started as
  work appears (one per 4 files found) and new workers start others, so the walking thread
  pays for few thread spawns and a 3-file project does not start 16 threads.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Walk on the calling thread publishing batches to a lock-free append-only feed; workers started on demand; three-phase parallel merge (sort shards → merge name ranges → names/rows per range) with a spin-then-park barrier** | stdlib 3.6–3.7 ms (from 6.5), Phoenix set 3.1 ms | ~550 lines (`feed.rs`, `table/cold.rs`), std only; output independent of scheduling (tested for 1–16 threads) | — | Lock-free code: covered by unit tests and the merge-equivalence test |
| B. ADR 0010 design (walk, then parse, then serial merge) | 6.5 ms | Simplest | — | Merge and walk dominate |
| C. rayon (`par_bridge` over the walk, `par_sort`, parallel reduce of shards) | Similar scan phase; reduce would re-intern names per level | Less code | — | New dependency in a hot crate; deterministic file IDs need extra care; reduce tree does more total work than a k-range merge |
| D. Parallel walk (work-stealing over directories) | Walk ~2× faster on wide trees | Deterministic file IDs need a sort or remap afterwards | — | The walk is already hidden behind scanning; gains ≤ 0.1 ms here |
| E. Mutex/Condvar for the feed and barrier | Measured convoy ~0.3 ms per barrier | Familiar | — | `Mutex` is disallowed on hot paths (tickets §3.4) |

## Decision
Option A.

- `list_sources` walks depth-first with each directory's entries sorted (yields `Path`
  order directly). `index_workspace` streams that walk: file IDs are assigned in walk order
  (deterministic), batches of 2 files (scanner) are published to `feed::Feed`, an append-only
  log of write-once slots in doubling segments; workers claim slots with one `fetch_add`.
  tree-sitter keeps walk-first, largest-first ordering (its tail matters more than overlap).
- Workers are started as work appears (`FILES_PER_WORKER` = 4 files each, up to the thread
  limit) by the walker and by the workers themselves; the count is closed when the walk ends,
  which fixes the merge's participant count.
- `table::ColdMerge` (three phases, see `table/cold.rs`): each worker sorts its shard (names
  by 16-byte prefix key + string, rows by local rank); names are split into prefix ranges from
  a shared sample and each worker merges, deduplicates and assigns global IDs (= string rank)
  for its range; then each worker writes its range's name text and hash slots, and remaps and
  merges its range of rows (cut from a sample of row module keys). The calling thread
  concatenates.
- Barrier: spin 1,024 iterations, then `park` until the last arrival unparks the parked
  workers (SeqCst flag/generation handshake).

## Reasoning
Performance: removes the serial merge (1.55 → ~0.4 ms including the parallel phases) and
hides the walk behind scanning; the remaining time is scanning CPU (docs/perf/a-10b-scanner.md).
Parking instead of yielding keeps idle workers from taking execution resources from their
hyperthread siblings; spinning first keeps the common near-simultaneous arrival fast. DevX:
std only, no unsafe; `tests/workspace_merge.rs` asserts the table equals a serial
`add_file` + `finish` for 1, 2, 3, 7 and 16 threads, and that tables are identical across
thread counts; `feed.rs` has concurrent-claim tests.

## Consequences
- `IndexStats::parse` now ends when the last worker finishes scanning; `merge` covers the
  parallel merge plus assembly; `walk` is the calling thread's walk (overlapped).
- `IndexStats::threads` reports workers actually started (fewer on small projects).
- A worker panic while scanning is caught so every worker still reaches the barriers, then
  re-raised.

## How to overrule
Return to ADR 0010's structure by walking with `list_sources` first and replacing
`ColdMerge` with `SymbolTable::merge` + `finish` (both still exist); the scanner itself is
unaffected.
