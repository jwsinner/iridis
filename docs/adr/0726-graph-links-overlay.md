# 0726 — Links and monitors: one on-demand request for the selection, satellites by a small force layout

**Status:** accepted; the "up to 31 children" limit is superseded by ADR 0936 (the whole shown subtree, chunked, capped at 10,000).
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** ADR 0720, spec §8.8.2

## Context
"Overlays: links and monitors for the selected node/subtree, optional small force layout
for that neighbourhood." The process table lists 8 links and monitors per row and only
2,000 rows.

## Decision
- **Links** on the toolbar turns the overlay on. While it is on, selecting a node sends
  one PROCESSES request for that process and up to 31 of its children (`Pids`,
  64 references per row, 256 KiB budget). Nothing is sampled in the background.
- **Edges** are curves: links in the accent colour, monitors in amber, bent apart so
  both between one pair stay visible. A supervisor's links to its own children are the
  tree's edges and are not drawn twice.
- **Processes outside the tree** (a linked process nobody supervises, a monitored one)
  are satellites: small pills with their PID, at most 24, placed around the selected
  node by a deterministic force layout (springs to the node, repulsion between
  satellites and from the cards near it; 120 steps, O(k²) on k ≤ 24). Ports and
  anything beyond 24 are counted in the footer.
- The footer says what the overlay shows ("3 links, 1 monitor"), or why not.

## Alternatives considered
- **Links of every process, always.** That is the whole process table every refresh,
  and a hairball of edges at 10,000 nodes.
- **A force layout for the whole graph with links as springs.** Unstable and slow
  (ADR 0721); the tree is the structure people reason about.
- **Placing satellites on a fixed circle.** Simple, but they land on cards; the force
  step keeps them clear of the neighbourhood at no noticeable cost.
