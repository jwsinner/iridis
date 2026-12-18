# 0412 — Terminal rendering: a custom GPUI element, damaged rows only, shaped lines reused by row hash

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-06, under spec §13.0 · **Tickets:** C-06

## Context
The terminal can receive tens of MB/s (a `cat` of a log, a compile). The UI thread must
stay responsive (performance first), and a frame must not rebuild the whole grid. ADR 0341's
console copied the visible screen into `StyledText` elements every frame (one div and one
text layout per row, allocated per frame).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One `Element` (`TermElement`): prepaint takes the emulator's damage into a reused `Frame` (only damaged rows rebuilt; a row is replaced only if its hash changed), shapes only rows whose hash has no shaped line, reusing the last frame's lines by hash (a scroll reshapes one row); paint draws background runs, selection, shaped lines on a cell grid (`force_width`), link underline and cursor** | Snapshot 1 µs per damaged row, 47.6 µs for a full 50×200 screen; no per-frame grid allocation (frame buffers ~28 KiB, reused) | Self-contained (`terminal/element.rs`) | Box-drawing and wide characters on the cell grid; combining marks stay with their base | A hash collision would keep a stale line (64-bit FNV over text, styles and wrap) |
| B. `StyledText` per row (ADR 0341) | A layout and allocations per row per frame | Simple | — | — |
| C. Draw every glyph with `paint_glyph` | Fewer layouts | Our own shaping, fallback fonts, ligatures | — | Font fallback and emoji become ours |

## Decision
Option A. The reader thread feeds the emulator in 16 KiB slices under the fair lock and
wakes the view through a bounded(1) channel, so a flood produces at most one pending
redraw; GPUI's frame pacing does the rest. A synchronized update (mode 2026) is flushed at
its deadline in prepaint.

## Consequences
- Measured in `docs/perf/c-06-terminal.md` (the `IRIDIS_PERF_TERMINAL` driver: frames,
  rows shaped, prepaint mean and max, the longest gap between frames during a flood).
- Deferred: IME composition, search in the terminal, ligatures off/on setting.
