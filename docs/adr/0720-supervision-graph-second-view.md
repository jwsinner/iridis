# 0720 — The supervision graph is a second view of the tree's models, not a second source

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** ADR 0711 (alpha scope), E-02 (incremental refresh), ADR 0292, spec §8.8.2

## Context
The founder asked for "another view of the supervisor tree and processes as more of a
graph or interactive tree people could move stuff around in or filter and search". The
RUNTIME view already has a supervision tree (E-02) and a process table, refreshed
incrementally from the helper. Spec §8.8.2 says the runtime workspace samples nothing on
its own: every request is an explicit action.

## Decision
- **Same data.** The graph (`runtime_ui/graph/`) reads the service's `SupervisionTree` and
  `ProcessTable` through the `Arc`s a refresh swaps. It follows a refresh by comparing two
  pointers per render; it has no model of its own beyond the drawing (`GraphModel`, built
  from the tree).
- **Its own requests are explicit actions only:** expanding a supervisor (the tree view's
  own `TreeOp::Expand`), the links overlay (ADR 0726), colouring or the mailbox filter
  (the PROCESSES request, shared with that tab) and Kill (ADR 0728). An auto-refresh,
  when the user turns it on, is the existing incremental refresh (ADR 0729).
- **Where.** SUPERVISION gets a Tree | Graph switch at the end of the tab strip. The
  selection is the view's (`Selected::Tree`), so switching keeps it: the graph selects
  and reveals the node, the tree list scrolls to it. The details panel and the state
  inspector on the right work for both.
- **What the graph shows of the tree.** Every node the tree has fetched, expanded or not
  (the tree list's expansion is its own; the graph collapses by its own keys). A
  supervisor the tree has not fetched shows a `+` chip; expanding it asks the tree.

## Alternatives considered
- **A separate RUNTIME tab with its own refresh.** Rejected: a second request stream for
  the same data doubles the helper's load, and two models of one tree drift.
- **A graph-only view replacing the tree list.** Rejected: the list is the fast, dense,
  keyboard-first view, and screen readers read it as a tree already (F-03a).
- **Building the graph from the process table (links).** Rejected as the base: links are
  not the supervision structure, and the table is limited to 2,000 rows. Links are an
  overlay instead (ADR 0726).
