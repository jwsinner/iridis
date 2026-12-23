# 1061 — glibc malloc limited to 2 arenas on Linux

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch G, under spec §13.0 · **Tickets:** hardening G · **Related:** ADRs 0041, 0625, 1060

## Context
The lead's 2-hour soak: anonymous RSS 100 → 416 MiB with a flat live heap (104–113 MiB).
Slopes from the warm-up's end: 96.5 MiB/h in the first hour, 37.2 MiB/h in the second. At
that rate a working day adds about 300 MiB that no allocation holds.

ADR 0625 had found glibc keeping free pages after each folder open and added
`malloc_trim(0)` 15 s after an open or a test run. It listed `M_ARENA_MAX` (option B) and
another allocator (C) as follow-ups needing the perf suite first.

## Attribution (ADR 1060's smaps breakdown)
40-minute soaks of main's debug build (the same binary; the arena limit set through
`GLIBC_TUNABLES=glibc.malloc.arena_max=N`), under Xvfb on phoenix-with-deps, warm-up
480 s, 70–74 cycles each. The three ran side by side, so their loads were high:

| Arenas | Load at the end | Anonymous RSS after warm-up → end | Anonymous slope | RSS slope | Live heap slope | Thread arenas | glibc heaps at the end (smaps) |
|---|---:|---:|---:|---:|---:|---:|---|
| default (8 per core) | 65 | 232 → 302 MiB | **90.7 MiB/h** | 92.3 MiB/h (fail) | 4.5 MiB/h | 103 | 240 MiB: 205 in thread arenas, 35 brk |
| 4 | 14 | 136 → 159 MiB | 30.3 MiB/h | 32.2 MiB/h | 0.0 MiB/h | 3 | 140 MiB: 89 in thread arenas, 49 brk |
| **2** | 48 | 140 → 139 MiB | **−0.8 MiB/h** | −0.3 MiB/h | 1.8 MiB/h | 1 | 84 MiB: 17 in the thread arena, 65 brk |

The live heap (malloc's handed-out bytes) was 96–112 MiB in all three.

- **Where it is.** Memory outside malloc (GPU and renderer buffers, the JIT's code,
  libraries' pools) was 1 MiB and flat. Thread stacks 2 MiB. Everything that grew was in
  glibc's heaps.
- **Why so many arenas.** glibc allows 8 arenas per core (128 on this 16-thread host). The
  IDE runs about 75 threads: 16 executor workers, 16 llvmpipe rasterizer threads, the
  index, Git, file watching, LSP and test-run threads, plus short-lived ones. A thread
  binds to an arena when it first allocates and keeps it. A new thread takes the arena of
  one that exited, if any is free, and otherwise makes a new one while under the limit;
  arenas are never destroyed. So the count is the most threads that were ever allocating
  at once: 103, reached in the first seconds of the open.
- **Why trimming did not stop it.** Each arena keeps the pages of the blocks it handed out.
  A block freed by another thread goes back to its own arena. `malloc_trim` returns only
  whole free pages, so every arena keeps its part-used pages and the free space between
  live blocks. With 103 arenas, each thread's transient work (a test run's output, a
  search, a reload) lands in a different, partly used heap, and the sum creeps up.

## Research
- **mallopt(3):** `M_ARENA_MAX` is "a hard limit on the maximum number of arenas". "The
  more arenas you have, the lower the per-thread contention, but the higher the memory
  usage." It must be set before the first allocation of the threads it should bind; the
  environment's `MALLOC_ARENA_MAX` and `GLIBC_TUNABLES=glibc.malloc.arena_max` set the same
  parameter. Since glibc 2.26 each thread also has a tcache (small blocks freed and reused
  without the arena lock), which takes most of the contention fewer arenas would add.
- **Practice elsewhere:**
  - Heroku's guide to glibc memory recommends `MALLOC_ARENA_MAX=2` for multithreaded
    processes whose memory grows, warning that it may cost speed.
  - Hadoop (HADOOP-7154) set 4 for its JVMs; Red Hat's note on RHEL 6 memory growth gives
    the same remedy. Ruby's discussion (Feature #14759) found one workload where 2 used
    more; it is workload-dependent and must be measured.
  - Zed adopted mimalloc as its global allocator and later made it opt-in (a `mimalloc`
    feature), keeping the system allocator by default.
  - Chromium (and so Electron and VS Code) replaced glibc malloc with its own
    PartitionAlloc on Linux.
  - IntelliJ is a JVM: its heap is bounded by `-Xmx`, and native memory is the JVM's.
- **Caches.** None of Iridis's caches showed: the live heap was flat in every run.
  Bounding a cache would not change memory that no allocation holds.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `mallopt(M_ARENA_MAX, 2)` first in `main` (glibc only)** | measured equal on `edit.input`, idle memory and a cold open of phoenix-with-deps (below); more threads share an arena's lock, which tcache takes most of | anonymous memory flat over a soak; nothing to install | none | a future allocation-heavy parallel job could contend: measure such jobs against `GLIBC_TUNABLES=glibc.malloc.arena_max=8` |
| B. `M_ARENA_MAX` 4 | measured equal | still grew 30 MiB/h in 40 minutes | none | the same |
| C. `M_ARENA_MAX` 1 | every thread on one lock, the UI thread's included | flat (ADR 0625's experiment) | none | the most contention for no further gain over 2 |
| D. Trim more often (a periodic `malloc_trim`) | a few ms per call, also when idle | does not return part-used pages, which is what grows | none | wakes an idle app |
| E. Another allocator (mimalloc, MIT; jemalloc, BSD-2) | usually faster; returns memory by its own policy | a C dependency built on every platform; the counting allocator in tests (ADR 0041) and the `malloc_trim`/`mallinfo2` code to rework | none | a larger change than the hardening window allows (ADR 0711: no new features); Zed tried mimalloc by default and went back to the system allocator |
| F. Bound Iridis's caches | none | nothing: the live heap was flat | none | addresses a cause that is not there |

## Decision
- **A, with 2 arenas** (`memory::ARENA_MAX`), set by `memory::limit_arenas()` as the first
  statement of `main`, before any thread exists. It logs `memory: malloc arenas limited to
  2`. With the soak's decorated maps a release build at an empty folder shows one thread
  arena besides the main one, and the log line.
- 2 rather than 4: both measured the same on every performance check, and only 2 kept the
  anonymous memory flat. Heroku's recommendation is the same number; Hadoop chose 4 for
  JVMs whose native threads allocate far more than Iridis's do.
- The `malloc_trim` after opens and test runs (ADR 0625) stays: it still returns the
  free pages a reload or a test run leaves at the top of the two arenas.

## Results
**Performance** (release builds in the run image under Xvfb; `main` is f41093d. The variants
ran in rotating order, round by round, loads 0.3–8):

| Check | Default arenas | 2 (`GLIBC_TUNABLES`) | 4 (`GLIBC_TUNABLES`) | 4 (`mallopt`, this branch's first build) |
|---|---|---|---|---|
| `edit.input` on large-file-10k, work p95 (frames, budget 1.0), median of 8 runs [range] | 0.37 [0.36–0.37] | 0.37 [0.37–0.39] | 0.37 [0.35–0.37] | 0.37 [0.37–0.39] |
| the same, painted p95 (frames) | 0.62 [0.60–0.64] | 0.62 [0.60–0.64] | 0.61 [0.57–0.63] | 0.61 [0.58–0.67] |
| lost frames | 0 | 0 | 0 | 0 |
| idle on phoenix-with-deps 90 s after the open, IDE RSS (3 runs) | 226.8–227.0 MiB | 221.1–224.9 MiB | 224.2–225.2 MiB | 224.2–226.4 MiB |
| the same, anonymous RSS | 67.9–68.6 MiB | 65.5–66.5 MiB | 65.8–66.4 MiB | 65.1–67.3 MiB |
| `ttw-phoenix-cold` (walk and index of phoenix-with-deps on every core), `index.workspace.cold` p50 per round of 3 runs | 145.9, 147.5, 149.8 ms | 146.5, 148.3, 143.5 ms | 148.6, 142.1, 149.0 ms | – |
| the same, `workspace.tree.cold` p50 | 85.9, 85.6, 89.7 ms | 80.2, 84.5, 77.7 ms | 86.2, 77.5, 82.0 ms | – |

The idle figures are this host's software renderer (RssFile includes lavapipe's LLVM,
133 MiB); `mem.idle`'s budget is for a GPU. What matters here is the difference: none, or
2–3 MiB less.

**The 2-hour soak** (`cargo xtask soak --minutes 120`, the same as `--hours 2`: debug build
under Xvfb, hexpm on phoenix-with-deps, warm-up 1440 s), beside the lead's run of main. The
branch's run had the journeys, the crash cases and the macOS and Windows checks beside it in
its first 40 minutes (load up to 16) and load 4.6 at the end:

| Series | Lead, main (f41093d) | This branch (845142a) |
|---|---:|---:|
| cycles (test runs cancelled) / samples | 245 (81) / 233 | 244 (81) / 233 |
| IDE RSS, start → end | 280 → 597 MiB (max 612) | 271 → 283 MiB (max 410) |
| anonymous RSS, after warm-up → end | 100 → 416 MiB | 105 → 105 MiB (97–156) |
| live heap | 104–113 MiB | 97–110 MiB |
| RSS slope after warm-up (budget 64) | 47.3 MiB/h | **1.3 MiB/h** |
| anonymous slope after warm-up (proposed 64) | 46.0 MiB/h | **1.4 MiB/h** |
| live heap slope after warm-up | 0.8 MiB/h | 0.8 MiB/h |
| hour 1 (1440–3600 s): RSS / anonymous / heap | 104.6 / 96.5 / 1.2 MiB/h | −0.4 / −0.4 / 1.6 MiB/h |
| hour 2 (3600–7200 s): RSS / anonymous / heap | 36.4 / 37.2 / 0.4 MiB/h | −1.3 / −1.7 / 0.7 MiB/h |
| thread arenas (smaps) | (not measured; 103 in the 40-minute run) | 1 → 1 |

Pass, with handles, threads and owned processes flat, no lost edits and redaction clean.
Between the warm-up and the end the main arena grew 17 MiB and the one thread arena shrank
by as much: the work moved between them and the sum stayed flat. Nothing else grew by more
than 0.1 MiB (`smaps-growth.txt`).

## Consequences
- The limit is set before any thread starts (`memory::limit_arenas`, first in `main`) and
  logged (`memory: malloc arenas limited to N`).
- A user's `MALLOC_ARENA_MAX` or `glibc.malloc.arena_max` in `GLIBC_TUNABLES` wins: the
  app leaves the limit alone.
- Only the IDE process: children (Expert, Mix, the app's VM) do not inherit a `mallopt`,
  and the BEAM uses its own allocators.
- glibc only (`target_os = "linux"`, `target_env = "gnu"`); compiled out on macOS,
  Windows and musl. The `malloc_trim` after opens and test runs (ADR 0625) stays.
- Tests keep the counting allocator (ADR 0041); it wraps the system allocator, so the
  limit applies under it too when the binary runs, not in unit tests (no `main`).

## How to overrule
- Per run: `MALLOC_ARENA_MAX=8 iridis` (or any value) or `GLIBC_TUNABLES=glibc.malloc.arena_max=…`.
- In the code: change `memory::ARENA_MAX`, or delete `memory::limit_arenas` and its call
  in `main.rs`.
