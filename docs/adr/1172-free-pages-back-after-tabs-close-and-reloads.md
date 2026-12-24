# 1172 — Free pages given back after tabs close and files reload, once things go quiet

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch P, under spec §13.0 · **Tickets:** hardening P (ZED-15) · **Related:** ADRs 0625, 1060, 1061, 1170, 1171

## Context
ADR 0625 calls `malloc_trim(0)` 15 s after a folder's first index and after each test run,
because glibc keeps freed pages resident until asked. The whole-IDE soak (ADR 1170) opens
30 files across three groups and closes them, switches a branch with 10 files open (40
files rewritten), and rewrites 40 files from outside. Its first runs showed the main IDE's
anonymous memory rising by ~100 MiB in the groups area and staying there until the next
test run, while the live heap (`mallinfo2`) stayed near 160 MiB:

| Main IDE, first runs (debug build, all areas) | Cycle ends | Live heap at idle |
|---|---:|---:|
| 14-minute trial, load 2.9 | anonymous 229 → 276 → 279 → 283 MiB | 155–167 MiB |
| 30-minute run (stopped at cycle 5 by a harness bug), load 6–18 | 282 → 312 → 323 → 321 MiB | 156–167 MiB |

Within a cycle, anonymous memory fell to ~167 MiB 15 s after each test run (ADR 0625's
trim) and climbed back by ~100 MiB in the next `groups` pass.

Nothing leaked: the pages were free. But a user who opens and closes many files, or
switches branches, without running tests, keeps that memory for as long as the session
lasts, and the system sees it as Iridis's.

## Research
- glibc returns free memory at the top of the main heap by itself (`M_TRIM_THRESHOLD`,
  128 KiB by default, dynamic once large blocks are freed). Free pages in the middle of the
  heap go back only through `malloc_trim`, which walks every free chunk and
  `madvise(MADV_DONTNEED)`s whole free pages. ADR 0625 measured it at 3–6 ms with
  phoenix-with-deps open, on a background thread.
- A closed tab frees its rope, syntax tree, highlights, folds, Git line markers and undo
  history; a reload frees the old text and tree. These are many small blocks spread through
  the heap: the case `malloc_trim` exists for.
- Lowering `M_TRIM_THRESHOLD` or `M_MMAP_THRESHOLD` does not help: neither returns pages
  from the middle of the heap.
- jemalloc and mimalloc return free pages on a timer (decay). Changing the allocator is a
  larger change than this window allows, and ADR 1061 measured glibc with 2 arenas as good
  as the others on `edit.input` and idle memory.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Closing a tab and reloading a file from disk also schedule the release; the release waits for 15 s with no trigger, and at most 60 s after the first** | one 3–6 ms trim on a background thread after a burst; none while tabs keep closing | — | — | a trim holds malloc's lock for a few ms, so a UI-thread allocation can wait: only after 15 s with no closes or reloads |
| B. A trim after every index rebuild | the same trim after every save | — | — | trims while the user types and saves |
| C. A periodic trim (every minute) | a trim a minute even when idle | — | — | wakes an idle IDE (ADR 1158) |
| D. Another allocator | unknown; a full re-measure | — | — | a new dependency in the hardening window |

## Decision
**A.** `memory::release_soon` keeps the first and last trigger of a scheduled release. The
release runs once `DELAY` (15 s) has passed since the last trigger, or `MAX_WAIT` (60 s)
since the first, whichever is sooner. The existing callers (a folder's first index, a
test run's end) keep their place. `Editors::remove_tab` and the reload after
"changed on disk" now call it too. Off glibc it is still a no-op.

## Measurements
Paired runs of the same debug build of the branch, with and without this change (the
"main" binary is the branch's soak probe on main's `memory.rs` and `editor/mod.rs`),
`cargo xtask soak --minutes 15 --only groups,git,bulk` (no test runs, so ADR 0625's trim
after a test run never fires), one after the other in `iridis-linux-run:spike`:

| | without (main) | with (branch) |
|---|---:|---:|
| Load average (1, 5, 15 min) at start → end | 7.4, 9.8, 9.2 → 15.6, 11.7, 10.0 | 15.6, 11.7, 10.0 → 3.3, 5.1, 7.5 |
| Cycles | 8 | 9 |
| Anonymous memory at cycle ends 3 onwards: mean (min–max) | 125.2 MiB (116.8–130.0) | 92.0 MiB (90.5–94.1) |
| Live heap, all samples (min–max) | 80.0–112.9 MiB | 68.2–110.9 MiB |
| Anonymous slope after the warm-up | 20.4 MiB/h | 26.8 MiB/h |
| Trims (`memory: freed pages returned`) | 1 | 18, each 0.3–7.9 ms on a background thread |

At each cycle's end the IDE held ~33 MiB less with the change. The slopes are both well
under the 64 MiB/h threshold; with the trims, anonymous memory swings more within a cycle
(it falls after each burst and climbs in the next), so a 15-minute slope says little
either way. The 2-hour run on the branch is in ADR 1171.

## Consequences
- **Tests:** `memory::tests::a_release_waits_for_quiet_but_not_for_ever` (the deadline:
  15 s after the last trigger, never more than 60 s after the first). The soak's `groups`,
  `git` and `bulk` areas show the effect in `areas.csv` (Δ anonymous per pass) and at each
  cycle's end.
- macOS and Windows: no change. Their allocators return free pages by their own policies.
  The founder's Mac checks in `README-macos.md` ("A long session") watch Activity Monitor
  after terminals are closed and after 30 files and a branch switch.
