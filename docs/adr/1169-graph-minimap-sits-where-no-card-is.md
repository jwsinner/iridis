# 1169 — The graph's minimap moves to a corner with no cards under it

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (U-01 polish, from batches F and G) · **Related:** ADRs 0730, 0731, 1065

## Context
The Supervision graph's minimap is drawn when the graph does not fit the view, always in
the bottom-right corner. With a graph taller than the view (the Files sidebar, the
Console dock and the inspector open), it covered the last workers and
`OtpLab.Registry.PIDP…` (`docs/demo/img/ho-minimap-before.png`).

## Decision
Each frame the minimap is drawn, a pure function (`scene::minimap_corner`) counts the
cards in view under each corner:
- the corners are bottom right, top right, bottom left (above the footer) and top left
  (not while the colour legend is there);
- the minimap stays where it is while no card is under it;
- otherwise it moves to the corner with the fewest cards under it, the earliest on a
  tie, and stays put when its corner is as good as any. This keeps it from hopping
  while the view pans.

The function walks the visible cards once and allocates nothing. The existing steady-frame
test now calls it in its loop and still asserts zero allocations. Click and drag on the
minimap follow the rect it was drawn in.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Move to a free corner (chosen)** | One pass over the visible cards per frame, no allocation | Nothing covered when a corner is free | The minimap moves only when it must | When every corner is covered, the fewest cards are |
| B. Fit the camera to leave room for the minimap | — | Smaller zoom on every graph that does not fit | Wasted space | The first view's zoom floor (ADR 1065) would be crossed more often |
| C. Make the minimap translucent | — | Cards still hidden | — | — |

## Tests
- `crates/ide-ui/src/runtime_ui/graph/scene.rs`:
  - `the_minimap_sits_where_no_card_is`: with a card under the bottom-right corner it
    leaves for the corner with the fewest cards (main is always bottom right). It also
    checks that a clear corner is kept, and that a corner that is not allowed is left.
  - `steady_frames_allocate_nothing` now includes the corner choice and still
    allocates 0 bytes.
- `docs/demo/img/ho-minimap-{before,after}.png` (1440×900, dark). Checked in both themes
  and both sizes.
