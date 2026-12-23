# 0724 — Graph painting: one custom element, linear culling, three levels of detail, cached text

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** ADR 0451 (design tokens), ADR 0730 (budgets)

## Context
"Custom GPUI canvas painting, culling, text only above a zoom level, no per-frame
allocation in the steady state", at 10,000 nodes, within a frame budget of a few
milliseconds of work.

## Decision
- **One element** (`graph/paint.rs`, `GraphCanvas`) paints everything with
  `paint_quad`, `paint_path` and shaped lines; GPUI elements are used only for the
  toolbar, legend, hover card and footer around it. Input is routed to the view by
  window mouse listeners gated on the canvas hitbox.
- **Culling** is a linear pass over the placement (a card's margin around the view);
  10,000 nodes take tens of microseconds, and there is no spatial index to keep up to
  date when nodes move.
- **Levels of detail by zoom:** below 0.16, a dot per occupied 3 px screen cell (so
  10,000 nodes in view paint a few thousand squares); from 0.16, cards with their kind
  stripe, status dot, badges, group stack and strip; from 0.5, text.
- **Text** is shaped once per node, line and font-size step and kept in a map;
  the size steps are geometric (6 %), so a zoom gesture reshapes only every few frames
  and a pan reshapes nothing. Dimmed nodes keep their text: a scrim of the background is
  painted over the card, so search and filters never reshape.
- **Steady frames allocate nothing:** the visible lists, the dot raster and the text
  cache reuse their buffers (a test asserts zero allocations for cull and hit-test).
  Paths (curves of pinned nodes and overlay edges) are built only when such edges are
  in view.
- **Minimap** (bottom right, only when the graph does not fit): dots precomputed when
  the layout changes, the view's rectangle; click or drag to move there.
- **Colours** come from the palette (`paint::Colors::of`), recomputed per render; the
  metric ramp is a palette function (ADR 0727). Both themes, no ad hoc colours.

## Alternatives considered
- **GPUI elements per node** (divs with text). Each is a layout node and an allocation
  per frame; 10,000 of them is far over budget.
- **An R-tree for culling.** Faster queries, but it has to be rebuilt as nodes animate
  or are dragged, and the linear pass is already a small part of the frame.
- **Scaling one shaped line per node.** GPUI cannot scale shaped text; reshaping at
  every zoom value costs milliseconds per frame during a pinch.
