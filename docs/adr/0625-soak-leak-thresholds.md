# 0625 — Soak: leak thresholds, and the free memory glibc kept after each folder open

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0041, 0620, 0621, F-05 (known limitations)

## Context
Spec §9.1 asks for a soak: "2-hour dogfood session or 100 run/cancel/reopen cycles: no
lost edits, no unbounded process or memory growth". F-03a's ticket adds periodic edits,
test runs and reloads on phoenix-with-deps, with memory and handle growth tracked against
a leak threshold.

`cargo xtask soak` (`xtask/src/journeys/soak.rs`) runs about one cycle a minute:

1. edit a rotating file, save, check the disk against the buffer, undo, save;
2. run that area's tests, cancelling every third run;
3. search the project and Go to File;
4. every fifth cycle, Refresh Project.

Every 30 s it samples the IDE from outside: RSS, open handles, threads, and the number
and RSS of its descendants. It also reads the probe's `usage`: the anonymous RSS on
Linux, and on glibc the live heap from `mallinfo2`.

The first 25-minute run on the debug build failed. Handles, threads and processes were
flat: handles 30 → 29, threads 74 → 74, and no extra owned process. **IDE RSS grew
522.8 MiB/h after warm-up**, from 298.5 to 561.9 MiB over 45 cycles, with load average
26. RSS stepped up 15–35 MiB at each Refresh Project and drifted slowly in between.

## Research
- **glibc malloc** (mallopt(3), malloc_trim(3)):
  - Each thread allocates from an arena it is bound to. By default there are up to
    8 × cores arenas on 64-bit.
  - Freed memory goes back to its arena's free lists. Only the top of the main heap is
    returned automatically (`M_TRIM_THRESHOLD`). A free page in the middle of a heap
    stays resident.
  - `malloc_trim(0)` (since 2.8) walks every arena and `MADV_DONTNEED`s every whole
    free page.
- **What an open does in Iridis:**
  - the walk, the index worker (its own thread per folder), Git, test discovery and the
    caches allocate on background threads;
  - the previous folder's tree and index are dropped on a background thread
    (`index_reset`, `index_published`).
  - So each open spreads its allocations over many arenas, and frees the last open's.
- **Experiment.** Twelve Refresh Projects, 25 s apart, on a phoenix-with-deps copy,
  sampled before each refresh:

  | Build | RSS at refresh 1 → 12 (MiB) | Per refresh | Live heap (mallinfo2) |
  |---|---|---:|---|
  | as shipped | 251 → 427, end 441 | +16 | not recorded (the figure was added after) |
  | `MALLOC_ARENA_MAX=1` | 240 → 256, end 256 | +1.4 | — |
  | `malloc_trim(0)` when the index is in | 248 → 292, end 295 | +4 | 79 → 82 MiB |
  | `malloc_trim(0)` 15 s after the index | 236 → 234, end 224 | ≈ 0 | 79 → 82 MiB |

  - The live heap is flat, so **Iridis does not leak**: the growth is free memory that
    glibc keeps.
  - With one arena it plateaus.
  - RssFile (the debug binary's text and lavapipe's `libLLVM`, ~148 MiB) can be evicted
    and faulted back in. That makes RSS noisy; the 224 at the end of the last row is an
    eviction. So the soak now also records RssAnon.
  - One `malloc_trim` takes 1–3 ms on a background thread (from the log).
- **macOS:** libmalloc's magazines madvise free regions under their own policy.
- **Windows:** the segment heap and the low-fragmentation heap (LFH) decommit free pages.
- Neither platform was measured here (no Mac here; the soak is Unix-only).
- **Symbols:** `mallinfo2` needs `GLIBC_2.33`. The binary already needs `GLIBC_2.39`
  (it is built on the 24.04 image), so this adds no requirement. `malloc_trim` is
  `GLIBC_2.2.5`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `malloc_trim(0)` on a background thread, 15 s after the work that freed the memory: a folder's first index, and the end of each test run. Calls within those 15 s fold into one (`ide-ui::memory::release_soon`, glibc only)** | 1–6 ms off the UI thread per call, at most one call per 15 s; each arena locked in turn while trimmed. A page given back and needed again costs a fault | RSS stays put across reloads and test runs | None | glibc-only; other allocators untouched |
| B. Cap arenas with `mallopt(M_ARENA_MAX, n)` at start | Lock contention when background threads allocate at once (index, walk, parse). Not measured against the perf budgets | Flat RSS | None | Changes allocation speed everywhere. Needs the perf suite rerun first |
| C. Replace the global allocator (mimalloc, MIT; jemalloc, BSD) | Often faster; returns memory by its own policy | A dependency on every platform; allocation profiles change | None | A large decision. Needs benchmarks against every budget and the counting allocator in tests (ADR 0041) |
| D. A periodic `malloc_trim` (e.g. every minute when idle) | A few ms a minute forever, also when nothing changed | Covers growth that has nothing to do with opens | None | Wakes an idle app |
| E. Do nothing; judge the live heap instead of RSS | None | RSS seen by the user grows ~16 MiB a reload, unbounded in practice | Activity Monitor or top shows a growing IDE | Hides it |

## Decision
- **A**, plus the soak's measurements.
- B and C are reasonable follow-ups. Both trade allocation speed, so the perf suite must
  be measured first. The founder can pick either later (performance > developer
  experience).
- The soak records RSS (judged), anonymous RSS and the glibc live heap (both
  informational) into `samples.csv` and the report. A leak shows in the heap. Allocator
  retention shows as RSS growth with a flat heap.
- **Thresholds** after a warm-up of 20 % of the run (at least 5 minutes on a run of an
  hour or more). Least-squares slope per hour:
  - IDE RSS ≤ 64 MiB/h. Two hours may then add one Refresh Project's worth of index and
    caches, but not a leak of a few kilobytes per keystroke.
  - Open handles ≤ 30 /h. One leaked per two cycles fails.
  - Threads ≤ 10 /h.
  - Descendant processes at a cycle's end ≤ the count after warm-up + 2. Expert's and
    Mix's short-lived helpers come and go.
- Lead, 2026-12-23: the four entries below are applied to `perf/budgets.toml` (36 budgets) and listed under `phoenix-with-deps` in `fixtures/manifest.toml`. `soak.anon_slope` is not applied yet; it needs the 2-hour soak first. These were proposed for `perf/budgets.toml`, which is protected.
  `cargo xtask soak` holds them in `soak::THRESHOLDS` until then. Proposed entries
  (schema `xtask/src/perf/budgets.rs`; slopes per hour, so the unit is per hour):

```toml
[[budget]]
metric = "soak.rss_slope"
fixture = "phoenix-with-deps"
unit = "MiB"
threshold = 64.0
note = "IDE RSS growth per hour after the warm-up (least squares), cargo xtask soak (ADR 0625)"

[[budget]]
metric = "soak.fds_slope"
fixture = "phoenix-with-deps"
unit = "count"
threshold = 30.0
note = "IDE open handles growth per hour after the warm-up (ADR 0625)"

[[budget]]
metric = "soak.threads_slope"
fixture = "phoenix-with-deps"
unit = "count"
threshold = 10.0
note = "IDE threads growth per hour after the warm-up (ADR 0625)"

[[budget]]
metric = "soak.extra_procs"
fixture = "phoenix-with-deps"
unit = "count"
threshold = 2.0
note = "descendant processes at a cycle's end above the count after the warm-up (ADR 0625)"
```

## Results after the change
Three 25-minute soaks on the debug build under Xvfb. Each measured from 5 minutes in,
about 45 cycles each with 9 Refresh Projects:

| Build | Load | IDE RSS slope (judged) | Anonymous RSS slope | Live heap slope | Handles, threads, processes |
|---|---:|---:|---:|---:|---|
| as shipped | 26 | **522.8 MiB/h: fail** | not recorded | not recorded | flat (+0.5/h, −0.8/h, +0) |
| trim after each open | 31 | **238.2 MiB/h: fail** | 238.9 MiB/h | 11.5 MiB/h | flat |
| trim after each open and test run (shipped) | 15 | **−170.3 MiB/h: pass** | 79.1 MiB/h; 28.1 from 10 minutes in | 6.0 MiB/h; 5.1 from 10 minutes in | flat (0.0, 0.0, +0) |

- In the shipped run the live heap held at 95–106 MiB.
- Anonymous RSS rose from 143 MiB at 160 s into a 217–285 MiB band by 8 minutes, and
  stayed in it.
- RSS's negative slope is the host evicting file pages under memory pressure. RSS
  includes the debug binary's text. That makes RSS a lenient judge on a loaded machine.
  Read the anonymous series beside it. If the lead prefers it, judge it on Linux as a
  fifth budget (`soak.anon_slope`, MiB, 64.0).
- 47 trims took 0.7–18.9 ms each, off the UI thread. The 18.9 was at load 15 with a
  test run's output being parsed.
- No lost edit, crash, leftover process or dirty `git status`. Redaction: pass.

## Consequences
- Each trim logs `memory: freed pages returned to the system (… in N ms)`.
- The journey probe's `usage` gains `anon_kib` and `heap_kib`. It is rewritten at least
  every 5 s, so the soak's reading of it is never stale.
- Not covered:
  - The soak runs on Linux and macOS only. The trim, the heap figure and the anonymous
    RSS are Linux-only.
  - A macOS soak has not been run.
  - The debug build's RSS includes ~150 MiB of evictable text. A release soak would
    show smaller absolute numbers.

## How to overrule
- Delete `crates/ide-ui/src/memory.rs` and its call in `workspace_index.rs`. Choose B
  or C in a new ADR.
- Change the thresholds in `soak::THRESHOLDS`, and in `perf/budgets.toml` once they are
  there.
