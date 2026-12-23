# 0936 — The links overlay covers the selection's whole shown subtree, in chunked requests

**Status:** accepted. Supersedes the "up to 31 of its children" part of ADR 0726.
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** E-06 (leftover), hardening A · **Related:** ADRs 0724, 0726, spec §8.8.2

## Context
E-06's links-and-monitors overlay sent one PROCESSES request for the selected process and
at most 31 of its children (`OVERLAY_PIDS = 32`, 256 KiB budget). Spec §8.8.2 asks for
"links and monitors for the selected node/subtree". Selecting `OtpLab.Supervisor` showed
the links of 32 of its processes, not its subtree; a grandchild's monitor was never drawn.
The helper accepts up to 100,000 rows and 16 MiB per request (`iridis_helper_ops`
`processes/1`), so the limit was ours, not the protocol's.

## Decision
- **What is asked for:** the selected process and every process below it that the graph
  shows (open groups and pages included), breadth first, so the nearest come first, at
  most `OVERLAY_MAX = 10,000` processes. Nodes without a PID ("N more", notices) are
  skipped.
- **How:** chunks of `OVERLAY_CHUNK = 1,000` PIDs, one PROCESSES request each, one after
  another on the background executor (64 references per row, 1 MiB budget per request).
  Nothing changes on the UI thread except a breadth-first walk of the model (10,000 nodes:
  well under a millisecond) and the existing apply.
- **Footer:** when the subtree is larger than the cap it says so: "(the nearest 10,000 of
  N processes)".
- **Painting:** an edge whose control box (both ends and the control point; a quadratic
  curve stays inside it) misses the canvas is skipped before its path is built, as cards
  are culled. With 32 processes this never mattered; with a subtree of thousands it does.
- **Only the part of an edge near the canvas is stroked** (`scene::clip_quad`): the curve
  is split into 32 chords, and the quadratic from the first chord that meets the canvas
  (grown by 4 px) to the last one replaces it (de Casteljau, so it is the same curve).
  The renderer outlines a stroke with tiny-skia and bins it into tiles over its whole
  length, and zoomed in, an edge to a far process is tens of thousands of pixels long. A
  profile of the links phase showed tiny-skia's quad stroker and the path binner at the
  top of the UI thread.
- **At most `OVERLAY_DRAWN = 1,000` edges a frame**: the first on screen, in the order
  they were asked for (nearest the selection first). When there are more, the footer adds
  "(the first 1,000 on screen drawn)"; zooming in shows the edges of that region. The cap
  bounds the count, the clipping each edge's length. The cap alone did not help (measured
  below): a thousand edges each tens of thousands of pixels long cost as much as ten
  thousand. The cap also bounds an old case: a single selected process with 10,000 links
  (a `Registry` partition, say) drew them all under ADR 0726 too.
- Still nothing is sampled in the background: the overlay is on only after Links is
  pressed, and reloads on selection or a refresh, as before.

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Whole shown subtree, chunked, capped at 10,000; edges clipped to the canvas, 1,000 drawn a frame (chosen)** | 10 small requests at most; the VM's `process_info` of 10,000 processes is milliseconds; off the UI thread | same code path as before | the overlay means what the spec says |
| One request for the whole subtree | one large answer (several MiB) holds the helper's budget | simpler | same |
| Keep 32 and add "load more" | cheapest | a paging UI for a debugging aid | partial picture by default |
| Straight lines clipped to the canvas (Liang–Barsky) | as cheap | simpler clipping | a link and a monitor between the same pair overlap |
| No cap on edges drawn, no clipping | 30–69 ms p95 a frame with 9,999 edges on screen (measured) | — | every edge, at a frame rate no one can use |
| Bundle the edges of one target into one drawn edge | cheapest at scale | a new drawing mode; a feature, not a fix (hardening window) | clearer hubs; later, if alpha users need it |
| Links of every process, always | the whole table every refresh (ADR 0726 rejected it) | — | a hairball |

## Consequences
- Selecting WorkerSup at 10,000 workers asks for its 10,001-process subtree's nearest
  10,000 (the supervisor and 9,999 workers) in 10 requests; the footer says "(the nearest
  10,000 of 10,001 processes)". The workers' links to WorkerSup are tree edges and are not
  drawn twice.
- **Measured** with the graph driver's links phase (ADR 0931): a process linked to every
  worker, WorkerSup selected, Links on, then the level-of-detail sweep again (240 frames).
  Release build, llvmpipe, shared host.
  - The overlay loaded 9,999 edges in ≤ 100 ms (the driver polls every 100 ms) in all six
    runs of the graph scenario.
  - Neither cap nor clipping (the graph scenario's six runs, load 6–12): the sweep's frame
    cost was p50 3.4–6.9 ms, **p95 30–69 ms** (CPU p95 30–53 ms).
  - The cap alone (2 runs, load 9–13, alternating with the above): p95 35–52 ms. No better.
  - Cap and clipping against neither (3 pairs, alternating, load 14–55): p50 0.9–1.0 vs
    3.4–8.8 ms, **CPU p95 1.9–2.0 vs 37–53 ms**, wall p95 4.8–10.0 vs 37–70 ms (the wall
    time above the CPU time is the load's preemption).
- `runtime.graph.frame` and `runtime.graph.layout` are unaffected when the overlay is off
  (the measured case): the overlay's code does not run then. With it on, the clipping and
  the cap keep its frame cost bounded by what is on screen.
