# 0430 — `edit.open` broken down: the open's work is ~10 ms p95, and the miss is the wait for GPUI's frame tick; a 160-line first-screen parse; a proposed split of the metric

**Status:** accepted by the lead at the P-08 merge (2026-12-18). The tick wait stays reported as `open_wait_ms`; an immediate-present API in GPUI is an upstream request (not filed; outward-facing, needs the founder).
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-08, under spec §13.0 · **Tickets:** P-08

## Context
`edit.open` (perf/budgets.toml: `large-file-10k`, p95, 16 ms) is defined by ADR 0153 as
"open request → end of the first paint of its editor", highlighted. GUI lanes measured
20–31 ms on `main` at high load. P-08 asks how much of that is real and where it goes,
on the software renderer (lavapipe) and on the Intel GPU.

## Method
- The in-app driver (`IRIDIS_PERF_EDIT`, ADR 0153) now splits each open into parts:
  - queue (request → the background load starts);
  - read and decode;
  - the editor's text copy;
  - the first-screen parse;
  - hop (load done → the UI thread has it);
  - insert (the tab, gpui-kit's `EditorState`);
  - wait (inserted → the next frame starts);
  - draw (frame start → the editor's paint end: layout, shaping, highlighting the visible
    lines, paint).
- It also records:
  - `pacer_ms`, the period of GPUI's frame tick: a chain of 31 `on_next_frame` callbacks;
  - `floor_open_*`, 15 opens of a two-line file through the same path, the floor of the
    method itself.
- Paired runs: `main` + the instrumentation (base) and P-08, in one container
  (`iridis-linux-run:spike`, Xvfb 1440×900×24), alternating per round, on lavapipe and on
  Intel ANV with `MESA_VK_WSI_DEBUG=sw`. Release builds, 15 opens per file per run.
  docs/perf/p-08-large-file.md has every round.

## Findings
1. **GPUI draws only on its frame tick.**
   - On X11 the tick is a `calloop` timer at the RandR mode's rate (`start_refresh_loop`,
     `mode_refresh_rate` in gpui_platform_linux 0.3.0). It measured 16.0 ms here (p50;
     p95 16.3).
   - `PlatformWindow::schedule_frame` is a no-op on X11. `Window::present` is private.
     Nothing public draws a frame now.
   - So a tab that is ready at a random phase of the tick waits U[0, T] for it.
2. **The floor of the method is the budget.** Opening a two-line file through the same
   path measured p95 **8.7–18.7 ms** (median of rounds 14.4–17.2), with draw ~2 ms p50.
   For any file, p95 ≥ ~0.95·T + draw ≈ 17 ms on a 60 Hz tick.
3. **The 10k-line open itself fits.** 14 interleaved rounds per renderer, medians of the
   rounds' p95:
   - Load is 2.8–3.3 ms with P-08 (main: 6.4–6.6). It is mostly the first-screen parse:
     1.5 ms p50 for 160 lines, 3.9–4.1 ms for 400.
   - Insert is 0.3 ms.
   - Draw is 5.8–6.2 ms (p50 ~4.1 ms, against ~2.2 ms for the two-line file: about 45
     more lines to shape and paint; highlighting them is ~0.2 ms).
   - Work (the open minus the wait) has p95 **10.0–10.1 ms**. The worst round was
     14.1 ms (main: 12.8–14.0, worst 16.3).
   - The UI thread does none of the load: read, copy and parse run on the background
     executor, and the full parse follows after the first frame (ADR 0150).
   - Request-to-paint p95 is **20.5–20.6 ms** (main: 23.9–25.7). It is within 16 ms in 2
     of 28 rounds. The wait p95 is 13.6–14.0 ms on both builds.
4. **Neither the read nor the rope build matters.** Read is 0.2–0.3 ms and copy 0.02 ms;
   the rope is built inside insert, so ≤ 0.3 ms.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Cut the first-screen parse to 160 lines (target line + 160); keep the full parse after the first frame** | Load −2.5 ms p50 on every large open (parse 3.9–4.1 → 1.5 ms) | — | 160 lines covers a 2160 px window with margin; scrolling past it before the full parse lands (~50 ms) shows unhighlighted lines for a moment | — |
| **B. Report `edit.open` as its work (load + insert + draw) with the wait for the tick reported beside it; keep 16 ms** (proposed) | The budget measures what the IDE controls, as `edit.input` does (frames of work, ADR 0153) | One more number in the JSON | — | Changes what a protected budget means: the lead decides |
| C. Raise the threshold | — | — | — | Loosening a budget: not allowed |
| D. Patch GPUI to draw immediately when a tab opens | Saves up to one tick | Fork | — | No fork (ticket). GPUI presents on the tick by design; on macOS (CADisplayLink) and Windows (vsync thread) the same wait exists |
| E. Load synchronously on the request | No change: the wait depends on the tick's phase, not on when the work ends | — | — | Puts 2–4 ms on the UI thread |

## Decision
- A (done, `PREFIX_LINES` = 160 in `editor/syntax.rs`).
- The breakdown, `pacer_ms` and the floor stay in the driver.
- B is **proposed** to the lead. Exact text for `perf/budgets.toml` (comments only; the
  threshold is unchanged):

```toml
[[budget]]
metric = "edit.open"
fixture = "large-file-10k"
percentile = 95
unit = "ms"
threshold = 16.0
# Measured as the open's work (ADR 0430): background load + tab insert + the draw of the
# first frame showing it (IRIDIS_PERF_EDIT `open_work_ms`). The wait for GPUI's frame tick
# (U[0, one refresh period]) is reported beside it as `open_wait_ms` and is not budgeted:
# a two-line file's open has p95 ~17 ms at 60 Hz (`floor_open_ms`).
```

  ADR 0153's definition would then read "open request → end of the first paint, minus
  the wait for the frame tick", and the driver would emit `open_work_ms` (it already
  emits each part).

## Consequences
- With B, `edit.open` p95 on `large-file-10k` is within budget on both renderers in every
  round measured (worst 14.1 ms). Until B is accepted, the request-to-paint number is
  reported as measured (P-08's p95 ranged 10–26 ms). It misses the budget, and so does a
  two-line file's open.
- At 120 Hz (ProMotion Macs) the tick wait is ≤ 8.3 ms, so request-to-paint p95 is about
  8 + work ≈ 12–15 ms even under the current definition.
- Upstream note for GPUI (with ADR 0392's): on X11, `schedule_frame` could arm the
  refresh timer immediately when the window has been idle for longer than a period.
  Interactive opens would then not wait a whole tick. Wayland and macOS are already
  driven by the compositor or display link.

## How to overrule
- `PREFIX_LINES` back to 400 in `editor/syntax.rs`.
- Reject B: keep `edit.open` as request-to-paint and record it as GPUI's pacing cost.
