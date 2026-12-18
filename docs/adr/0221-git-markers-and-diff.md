# 0221 — Gutter change markers: incremental line-hash windows with a bounded Myers diff; whole-file and diff-view diffs on imara-diff Histogram

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-09 (core), under spec §13.0 · **Tickets:** C-09 · **Spec:** VC-01 · **Related:** ADRs 0220, 0225

## Context
Gutter markers compare the **buffer**, which is unsaved and not on disk, with the index
(default) or `HEAD`. They must update on every keystroke. C-09's target is "well under
1 ms per typical edit in a 10k-line file", off the UI thread. Under tickets §3.4 a
keystroke path also allocates nothing. The diff view needs git-like hunks with line
numbers on both sides.

## Research
**Line model.** The base and buffer are each split into LF lines, `\n` included, plus
ropey's phantom last line. Each line is reduced to an xxh3-64 hash. Equal hashes mean
equal lines; a false match needs a 64-bit collision. The buffer side is computed from
the `ide_doc::Rope` with `Rope::chunk(pos)`; ropey's `chunks()` iterator allocates
128 B, so it is not used.

**Incremental update** (`LineMarkers::update(&Rope, ByteChange)`):
1. `ByteChange{prefix, suffix}` is the unchanged byte prefix and suffix. It comes from
   the editor's edit ranges (`from_edits`, `from_doc_edits`).
2. It maps to the dirty rows by counting from both ends. Only those rows are re-hashed,
   and they are spliced into the row-hash table.
3. The **window** is the dirty rows widened to the hunks they touch. The window is
   re-diffed against its base lines; the other hunks only shift.
4. The window diff is a **bounded Myers** O((N+M)·D) diff, written from Myers' 1986 paper.
   It reuses its buffers, with D ≤ 256 (trace ≤ 264 KB).
   - When one side has at most 8 lines and the other more than 64 (a line retyped as a
     long insertion), the short side is matched in order. That is O(N·M) and exact when
     the short side is one line.
   - When the bound is exceeded, the window becomes one replaced block and
     `needs_recompute()` is set. The owner then runs `recompute` off the UI thread.

**Whole-file recompute** (open, base change, after a coarse block): imara-diff
Histogram over the precomputed hashes.

**Diff libraries,** measured on `large-file-10k` (10,051 lines, 277 KB), base against a
copy with N scattered line edits. Median of 50 runs, wall clock, including each
library's own line interning:

| N edits | imara-diff Histogram | imara-diff Myers | similar Myers | similar Patience |
|---:|---:|---:|---:|---:|
| 20 | 640 µs | 534 µs | 1,200 µs | 1,555 µs |
| 500 | 2,036 µs | 734 µs | 2,377 µs | 1,796 µs |

Interning alone is 377 µs of imara-diff's time. ide-git passes its own xxh3 hashes, so
its whole-file recompute is **677 µs median** (20 hunks, including hashing the rope).
`similar` (Apache-2.0, already in the lock file) is about 2× slower and allocates per
line. Neither library offers a windowed, allocation-free incremental mode, hence the own
Myers.

**Measured keystroke path** (`benches/instr_git.rs`, Callgrind, 20 hunks present; and
`examples/markers_timing.rs`, wall clock):

| Case | Instructions | Wall clock |
|---|---:|---:|
| char in an unchanged line | 3,971 | |
| char in a changed line | 4,067 | |
| Enter mid-line | 8,200 | |
| join two lines | 45,450 | |
| paste 50 lines | 76,913 | |
| 20,000 chars typed at one place (one long hunk) | | median 0.47 µs, p99 3.8 µs, max 16 µs |
| backspacing them | | median 0.43 µs, p99 3.8 µs |
| paste/delete 50 lines | | median 2.2 µs, p99 3.7 µs |
| paint 60 gutter rows | 1,023 | |
| whole-file recompute | 8.5 M | 677 µs |
| `BaseLines::new` (10k lines) | 1.25 M | |

`tests/allocs.rs` checks that, after warm-up, `update` and `markers()` make **zero
allocations**.

Before the in-order path, typing a long insertion inside one base line took 53 µs per
keystroke: Myers searched to D = 256 and gave up.

**Memory per open file:**
- the base: the blob bytes (shared `Arc<[u8]>`), plus 12 B per base line (start and hash);
- the buffer: 8 B per row;
- 16 B per hunk;
- the Myers trace, up to 264 KB, which grows only after a large window.

For 10k lines that is about 200 KB plus the text.

**Diff view** (`FileDiff`, `diff_file`):
- imara-diff Histogram, as `git diff --histogram`, with `postprocess_lines`, imara-diff's
  indent heuristic (git's default `diff.indentHeuristic`). It is not ported from git.
- Lines are byte-exact (`text(line)` returns the bytes), with 1-based numbers on both
  sides. Hunks are git-style, with configurable context (default 3), and `to_unified`
  produces patch text.
- Binary content uses git's documented heuristic (NUL in the first 8000 bytes) and is
  reported as binary with no hunks. Bases above `MAX_BASE_BYTES` (32 MiB) are not read.
- Sides: index or `HEAD` on the old side; the worktree file, a buffer (`NewSide::Buffer`)
  or the index (a staged diff) on the new side.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Line hashes + incremental bounded Myers windows; imara-diff for whole files and the diff view** | 4–80k instructions per keystroke, zero allocations | One small own algorithm (about 250 lines, tested against an LCS oracle and 2,000 random edit sequences) | Gutter stable while typing; hunks match `git diff --histogram` shapes | Coarse block if the bound is exceeded (recompute follows) |
| B. Whole-file imara-diff on every keystroke (debounced) | 0.7 ms+ per edit, allocates | Simplest | Gutter lags the debounce | Scales with file size |
| C. similar | 2× slower than imara-diff | Popular API | — | Allocates per line |
| D. Shell out to `git diff` | Spawns, temp files for the buffer | — | — | Writes temp files; latency |

## Decision
Option A. `LineMarkers` is the gutter API. `FileDiff::compute` / `diff_file` serve the
diff view. Myers stays the bounded windowed diff. Whole-file work uses imara-diff
Histogram, for git-like hunks.

## Reasoning
1. **Performance.** A keystroke costs about 4k instructions (about 1 µs), three orders
   of magnitude under the 1 ms target, and allocates nothing. The target is met on the
   UI thread, so the "off the UI thread" requirement only applies to `recompute`, which
   the owner can run on a worker.
2. **Developer experience.** The API takes the editor's own edit ranges. There is one
   update call per edit and one paint call per frame.
3. **UI polish.** Markers never flicker through a debounce. Histogram plus the indent
   heuristic gives the hunk shapes users know from `git diff`.

## Consequences
- The GUI calls `update` with every edit and, when `needs_recompute()` is set, schedules
  `recompute` on a worker (see the checklist in crates/ide-git/README.md).
- At 500 scattered edits, Histogram is 2.8× slower than Myers for whole-file recompute.
  Recompute could switch to Myers if it ever shows up in profiles; the diff view keeps
  Histogram.

## How to overrule
Call `recompute` instead of `update` (option B); no API change is needed.
