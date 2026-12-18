# 0153 — In-app editor benchmark for `edit.input` and `edit.open`

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** B-02 (§9.1 budgets)

## Context
`perf/budgets.toml` budgets `edit.input` (one frame, p95) and `edit.open` (10k-line cached
file to first highlighted paint, 16 ms p95), but `perf-e2e` has no editor scenarios and
`perf/` is protected for this ticket. B-02 must still measure them, on Linux under Xvfb
(software rendering).

## Research
- gpui 0.3.0 `window.rs`: next-frame callbacks run when the *next* frame request starts,
  before it draws; frames are paced, and windows that aren't active are capped at 30 fps
  (`WindowOptions::inactive_frame_interval`, default 33 ms). An Xvfb window without a window
  manager is never active: the first run measured 19 ms / 65 ms per keystroke, almost all
  pacer wait.
- `Window::dispatch_keystroke` drives the same key path as a real key press (minus the OS).
- A zero-size `canvas` placed after the editor paints after it in the same frame.

## Alternatives

| Option | 1. Performance (measurement quality) | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. New `perf-e2e` scenarios | Same markers through the harness | Best long-term | — | Protected path for B-02 |
| **B. In-app driver behind `IRIDIS_PERF_EDIT`** | Internal markers, per-phase split | One env var, JSON out | — | Not yet in CI |
| C. External xdotool typing + screenshots | Includes X server latency, coarse | Fragile | — | Timing noise |

## Decision
B. `IRIDIS_PERF_EDIT=<out.json>` (`ide-ui/src/perf_edit.rs`): after `ttw.s1`, generate
10k/50k-line files (`ide_index::testgen::large_file`), open each 15 (5) times and type 200
characters mid-file every 30 ms. Recorded: open request → end of the first paint of its
editor (split into background load, tab insert, frame draw); keystroke → handled, → end of
the paint of the frame showing it (`painted`), → next frame request (`next_frame`), and
`work` = handled + that frame's draw (workspace render start → editor paint end). Under the
driver the window opts out of the inactive-window cap. The driver discards its edits and
quits. Run: `xvfb-run iridis-release <folder>` with `IRIDIS_PERF_EDIT` and a fresh
`IRIDIS_DATA_DIR`.

## Reasoning
Internal markers isolate the IDE's work from the frame pacer and the X server; the split
shows where time goes (it found the soft-wrap first-layout cost, ADR 0150). Moving the same
probes into `perf-e2e` later is mechanical (ticket for the perf lane: add `edit-input` and
`edit-open` scenarios reading this JSON).

## Consequences
`painted` includes waiting for the next frame tick (≤ 16.7 ms at 60 Hz), so it is the
user-visible number; `work` is the CPU cost. Both are reported, labelled software-rendered.

## How to overrule
Delete `perf_edit.rs` and its three call sites (`main.rs` window option, `Workspace::render`,
`Editors` render/insert hooks); nothing else depends on it.
