# 0721 — Graph layout: a linear-time tidy tree (Buchheim), left to right by default

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06

## Context
The ticket asks for a tidy tree layout, top-down or left to right, in linear time, for up
to 10,000 nodes, recomputed when a refresh changes the structure within a frame budget.

## Research
- Reingold–Tilford (1981) gives the classic tidy drawing (parents centred over children,
  subtrees as close as they can be without overlapping, mirror-symmetric). Walker (1990)
  extended it to n-ary trees but is quadratic in the worst case. Buchheim, Jünger and
  Leipert ("Improving Walker's algorithm to run in linear time", 2002) fixed that with
  threads, ancestor pointers and deferred shifts.
- Observer and most BEAM tools draw supervision trees left to right: labels are wide
  (`Elixir.OtpLab.WorkerSup`) and trees are shallow and broad, so a level per column
  wastes less space than a level per row.

## Decision
- **Algorithm.** Buchheim–Jünger–Leipert, written from the paper (`graph/layout.rs`):
  iterative first and second walks (no recursion: 10,000 nodes in a chain must not
  overflow a stack), buffers reused between layouts. Sibling separation 1 slot, cousin
  separation 1.35 slots, so subtrees read as groups.
- **Orientation.** Left to right by default (cards 200 × 46 world units, 72 between
  levels); top down on the toolbar. The choice is saved with the project's layout
  (ADR 0725).
- **Edges** are orthogonal elbows (parent stub, a bus, child stubs): they never cross a
  card in a tidy tree and read as a tree, not a mesh.
- Tests: no overlaps on 200 random forests, nested subtrees, same structure → same
  positions, 10,000 nodes in linear time.

## Alternatives considered
- **Layered (Sugiyama) layout.** For DAGs, with crossing minimisation; worse than linear
  and nothing to gain on a tree.
- **Radial tree.** Compact, but labels at angles are hard to read, and a restart in one
  branch would not change the others' places anyway.
- **Force-directed for the whole graph.** O(n²) per step, never settles the same way
  twice, and nodes move on every refresh: the opposite of "stable between refreshes". A
  small force layout is used only for the links overlay (ADR 0726).
- **A library port** (d3-hierarchy's tree, ISC). Licence-compatible, but it is
  recursive and allocates per node; the paper's algorithm is short enough to own.
