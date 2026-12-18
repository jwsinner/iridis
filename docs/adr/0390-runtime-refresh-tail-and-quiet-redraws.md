# 0390 — Runtime refresh tail: where it came from, quiet redraws while a refresh is in flight, the apply as a pointer swap

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-07, under spec §13.0 · **Tickets:** P-07

## Context
ADR 0346 measured the RUNTIME view's refresh spans in `runtime-otp-lab-10k`. The software
renderer missed both budgets at p95 (`runtime.refresh.full` 26.5 ms against 25,
`runtime.refresh.incremental` 24.1 ms against 10) with p50s of 14.8 and 4.9 ms. The ticket
supposed the tail was the wait for the UI thread while software rendering held it, and
asked for that to be measured first.

A span runs from the driver's request to the moment both models (the supervision tree and
the process table) are applied on the UI thread. ADR 0391 split it into the worker's part
(queued → ran → VM answers → decode → done) and the hand-off (done → the UI thread got it →
applied). It also logged every frame (workspace `render`, painted, GPUI's frame duration)
on the same clock.

## What the breakdown showed (main + diagnostics, llvmpipe, 4 rounds of 11 runs; Intel, 1 round)
- **Hand-off:** 0.01–0.10 ms when no frame was in flight. A full refresh waited for a
  frame in 12 of 44 spans on llvmpipe (2.0–7.1 ms) and in 6 of 11 on Intel (3.5–15.4 ms).
  No incremental span waited.
- **Every one of those frames was ours.** When the helper attached, `RuntimeService` cleared
  "Waiting for :otp_lab" and called `cx.notify()` right before emitting `Ready`, and `Ready`
  is what starts the full refresh. The frame for that notify started inside 30 of 88 spans,
  and the full refresh's results arrived while it rastered.
- **Apply:** ≤ 0.04 ms. The workers already built the models; the UI thread moved two
  `Arc`s and dropped the old ones.
- **The incremental tail was the worker, not the UI thread.** Its parts waited for the VM:
  the tree up to 5.7 ms (p50 1.85, p90 5.5; only 1 of 11 supervisors answered
  "unchanged"), the process delta 3.4 ms. Under load from other lanes this grew to a 17–29 ms p95. ADRs 0394 and 0395
  fix the helper side.
- **The RUNTIME view is cheap to render:** 24 visible tree rows in `uniform_list` take
  0.09 ms per frame; the whole frame's CPU side (every view) is 1.4–1.5 ms median. ADR 0392
  has the frame cost table.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Quiet redraws: while a refresh (the driver's group, a tree job or a process job) is in flight, a redraw the service would request waits for the refresh's own redraw (a new request after 100 ms, `QUIET_MAX`, goes out); the attach redraw is deferred behind `Ready` and goes through the same gate. Workers build the `Arc`s, so the UI thread only swaps pointers** | Removes every frame of ours from the span: 0 of 110 spans on llvmpipe had a frame after | One small state machine (`Quiet`) with a unit test | "Waiting for :otp_lab" stays on screen until the first refresh draws (10–30 ms) | Frames from other views can still land in a span (1 of 22 on Intel) |
| B. Keep the notify; apply before the frame (higher priority) | None: a frame in flight cannot be preempted (ADR 0392) | — | — | — |
| C. Draw the RUNTIME view from a precomputed row cache | The view costs 0.09 ms; precomputing moves work into the span | More state | — | Slower span |
| D. Publish the models from the worker (`ArcSwap`) | Moves the span's end, not what the user sees | — | — | Gaming the metric (ADR 0392, rejected) |

## Decision
Option A. `Quiet::request(in_flight, now)` returns true (draw now) when nothing is in
flight; otherwise it records when the first held redraw was asked for and lets a request through
once `QUIET_MAX` has passed since then. `Quiet::settle` lets a held redraw through on the
next tick after the refresh ends without drawing, and `Quiet::drawn` clears it when a refresh's own redraw
happens. The `!ok` attach path (an error to show) still notifies at once.

The RUNTIME view's render is unchanged: it is already virtualized and costs ~4 µs a row.

## Consequences
- In the after rounds the hand-off is ~0.1 ms at p50 and ≤ 3 ms at p95 (frames of other
  views). The spans are now the worker's time.
- The same pattern (do not request a frame of your own right before results you are
  waiting for) is applied to git status in ADR 0393.
- A held redraw goes out with the refresh's own redraw, or on the next tick (50–250 ms)
  if the refresh ends without one. A new request after `QUIET_MAX` goes out at once, so a
  stream of changes is never held longer than 100 ms. A refresh takes 10–30 ms, so in
  practice a redraw waits for that refresh.
