# 1161 — Redraws keep the lines below them; the readable view takes a redraw's last frame

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (batch M follow-up, O-01) · **Related:** ADRs 0800, 0801, 1142

## Context
ADR 1142 made cursor-up redraws rewrite the lines they move over within a 100-line
screen. Two gaps were left:
- **Cursor down.** On cursor-up the lines below the cursor were dropped, on the
  assumption that they would be redrawn. A program that redraws one line and moves back
  down with `ESC [ n B` lost them. On main, rewriting `fetch b` in a list of three and
  going back down left `["Resolving", "fetch a ...", "next"]`. Even the rewritten line
  was lost.
- **The readable view** fed every frame of a multi-line progress display into its
  append-only model: 50 frames of a two-line display gave 100 lines.

## Decision
1. **Lines the cursor moves up over are kept** in `LogBuf::below` until written. The
   following move back down over them without changing them:
   - cursor down (`ESC [ n B`);
   - next line (`ESC [ n E`, which also returns to column 1);
   - a line feed.
   Only written text replaces a line. ADR 1142's bounds hold:
   - lines are cut at 64 KiB (`LINE_CAP`);
   - the cursor stops at the top of a 100-line screen;
   - `below` never holds more than the screen;
   - one sequence moves at most 1,024 lines.
   A raw 0x19 byte (the down marker) is dropped like a raw SUB.
2. **The readable view takes only settled lines.** These are complete lines that no
   redraw can reach any more:
   - before the program first moves up, every complete line is settled at once, so
     ordinary output has no delay;
   - after a cursor-up, the last lines as far up as a redraw has reached wait, and the
     view shows them as its live tail;
   - when the run ends (`settle`), everything is settled.
   A line the view took before a redraw rewrote it is reported once
   (`take_rewritten`), and the view takes its final text again. The model is
   append-only, so a progress display shows at most its first frame (taken before any
   redraw was known) and its last, never every frame in between.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep the lines below, settle before the readable view (chosen)** | A `VecDeque` of at most 100 lines, touched only on redraws; `log.flood.*` level with main | Nothing a program keeps is lost | The readable view shows the final frame | The first frame of a redraw is still in the readable view (append-only model) |
| B. A terminal grid for pipe mode | A cell grid per run; cost on every byte | Exact | Exact | A second terminal model (batch N's area) |
| C. Rewrite readable lines in place | Model edits and re-recognition | Exact | Exact | `ide_output::Output` is append-only by design (ADR 0801); a larger change than the hardening window allows |
| D. Leave it (main) | — | Lines lost below a redraw | 100 lines for a 2-line display | — |

## Perf
`log-flood-50k` (`cargo xtask perf-e2e --exe`, release builds of main d518b31 and this
change, alternating, 3 rounds of 5 runs, llvmpipe in the run container):

| Round | Load (1 min) | `log.flood.frame` p95 main / branch | `log.flood.latency` p95 main / branch |
|---|---|---|---|
| 1 | 4.9–8.2 | 2.7 / 12.2 ms | 89.2 / 88.0 ms |
| 2 | 8.2–8.6 | 3.1 / 4.1 ms | 58.6 / 59.1 ms |
| 3 | 7.0–8.0 | 2.3 / 2.8 ms | 58.1 / 57.9 ms |

The budgets are 8 ms and 100 ms. The 12.2 ms is a single frame of 9 in one run. Main had
a 10.9 ms frame in the same round, and with 8 frames a run the p95 is the worst frame.
The append per 4 KiB chunk is level: p50 12–26 µs on both. No budget change.

## Tests
- `crates/ide-ui/src/runtime_ui/log.rs` (`hardening_o`):
  - `cursor_down_after_a_redraw_keeps_the_lines_below` failed on main (`left:
    ["Resolving", "fetch a ...", "next"]`);
  - `settled_lines_wait_only_for_redraws`;
  - `lines_kept_below_stay_within_the_screen`.
- `crates/ide-ui/src/readable/feed.rs::the_log_feed_takes_the_last_frame_of_a_redraw`
  failed on main (`left: ["Fetching", "a 0%", "b 0%", "done"]`: the last frame was never
  taken).
