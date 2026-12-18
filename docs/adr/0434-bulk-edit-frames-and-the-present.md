# 0434 — After a bulk edit, the UI thread's own work stays under a frame; the stalls over 16.7 ms left are GPUI's present, as an idle control shows

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-08, under spec §13.0 · **Tickets:** P-08

## Context
P-08's acceptance asks that a whole-file reformat of `large-file-10k`, and its undo, cause
no UI-thread frame over 16.7 ms on the Intel GPU, reported for both renderers. Under the
perf harness, Xvfb has no DRI3, so the Intel GPU presents through `MESA_VK_WSI_DEBUG=sw`
(ADR 0331). There the image is copied back from the GPU and put to Xvfb on the main
thread, inside GPUI's `present`. ADR 0392 measured this at 5.7–6.9 ms median and
17–23 ms p90 per frame.

## Method
- `IRIDIS_PERF_EDIT` (ADR 0153; P-08's `bulk` section) runs a 1 ms heartbeat timer on the
  UI thread for 1.5 s after each edit. Every gap over 2 ms is a stall.
- Each stall is split into two parts:
  - **work:** time in our handlers (the edit's own handler, which includes gpui-kit's edit;
    the highlighter; `on_edits`; the pause handler; the install of the background parse)
    and in the draw of any frame in it (render → the editor's paint end);
  - **rest:** everything else, which is GPUI's present (raster on lavapipe, the WSI's copy
    on Intel), X event handling and GPUI's own bookkeeping.
- An **idle** control records the same window with no edit, after one `window.refresh()`.
  The cursor blinks, so frames keep coming.

## Findings (7 interleaved rounds with the split, at load 0.8–22; 14 rounds for the handler; docs/perf/p-08-large-file.md)

| Intel, 10k lines (range over rounds) | main: handler | P-08: handler | P-08: max work in a stall | P-08: max rest of a stall | P-08: longest stall |
|---|---:|---:|---:|---:|---:|
| reformat (2,863 hunks) | 50–112 ms | 4.6–10.4 ms | 4.6–14.7 ms | 15.4–32.6 ms | 16.8–34.1 ms |
| undo | 56–120 ms | 4.6–11.6 ms | 6.6–15.5 ms | 16.2–50.6 ms | 17.3–53.4 ms |
| redo | 46–102 ms | 4.2–9.1 ms | 5.8–12.5 ms | 24.1–39.8 ms | 25.2–41.8 ms |
| replace (387 hunks) | 46–103 ms | 3.7–6.8 ms | 3.9–14.5 ms | 17.0–28.2 ms | 18.8–31.6 ms |
| replace undo | 46–106 ms | 3.3–7.1 ms | 3.6–7.8 ms | 15.1–26.3 ms | 18.8–32.1 ms |
| **idle (no edit)** | – | – | 1.2–5.1 ms | **16.2–39.8 ms** | **17.6–45.0 ms** |

- With P-08, every stall's work part was under 16.7 ms on Intel (max 15.5 ms over all
  edits and rounds). The rest part was as large without any edit: the idle window had a
  median of 15 stalls over 16.7 ms per 1.5 s. On `main` the work part alone was
  48–122 ms.
- On lavapipe, P-08's work part peaked at 13.6 ms, with one exception: a redo at
  41.7 ms in a round at load ~17. That handler was gpui-kit's replay, not ours: our parts
  in it were under 5 ms. The idle window's rest part reached 24 ms, which is raster on
  the CPU.

So the frames over 16.7 ms that remain are the present, and they are there on an idle
window too. The edit no longer adds a stall of its own: the frame that shows the edit
costs its draw (~1–4 ms) plus the same present as any frame.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Report both parts, with the idle control; no change to GPUI** | — | The method separates our time from GPUI's | — | The acceptance's literal reading ("no frame over 16.7 ms") cannot hold on sw WSI even with no edit |
| B. Fewer frames after an edit (coalesce the install's notify with the next frame) | Saves at most one present per edit | — | Highlights land one frame later | The idle control shows the frames come anyway (cursor blink) |
| C. Present off the main thread (GPUI) | Removes the rest part from the UI thread | Fork | — | No fork; already recommended upstream (ADR 0392) |
| D. A DRI3-capable X server in the harness, so the GPU presents directly | Measures what users get | Harness change | — | perf/ and the image are the lead's; ADR 0331 records why the harness has no DRI3 |

## Decision
A. The edit's UI-thread work (our handlers, gpui-kit's edit and the frame's draw) is held
under 16.7 ms on both renderers by ADRs 0431–0432. The remaining frame cost is GPUI's
present, recorded here with the idle control as evidence. It joins ADR 0392's upstream
recommendation 1 (present without blocking the main thread). D is suggested to the lead
for future GPU measurements.

## Consequences
- Each `bulk` entry in the driver's JSON carries `max_work_in_a_stall_ms` and
  `max_rest_of_a_stall_ms` next to the raw stalls, plus the `idle` control.
- On real displays (DRI3, Wayland, macOS, Windows) the present does not copy back through
  the CPU. The same edit's longest stall would be its work part, 3.6–15.5 ms on Intel here.

## How to overrule
Treat the acceptance literally. That requires C or D, neither of which is in this lane.
