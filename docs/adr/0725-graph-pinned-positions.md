# 0725 — Dragged positions are offsets by stable key, saved per project outside the project

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** ADR 0722

## Context
"Drag nodes; pinned positions saved per project keyed by application and child ID (not
PID); Reset layout."

## Decision
- **A pin is an offset** from the node's tidy place, keyed by the node's stable key
  (ADR 0722), and it moves the node's whole subtree with it. A layout change elsewhere
  (a new child) moves a pinned node with its parent, so it never lands on top of
  others' places.
- **Stored** in `<data dir>/graph-layouts/<hash of the project root>.json`: version 1,
  the orientation, and per pin its key, offset and a readable path
  (`otp_lab › OtpLab.Supervisor › OtpLab.Config`) for anyone reading the file. Written
  atomically (temporary file and rename) off the UI thread when a drag ends. Nothing is
  written into the project.
- **Only stable keys pin.** A DynamicSupervisor's child (keyed by PID) can be dragged
  for the session but is not saved: after a restart it is another process.
- **Reset Layout** (toolbar, context menu) removes every pin. Switching the orientation
  also clears them (an offset dragged in one orientation lands anywhere in the other).
- A pinned node's edge to its parent is a curve (it no longer sits on the bus).

## Alternatives considered
- **Absolute positions.** Survive nothing: any change in the tree above moves the tidy
  places under them.
- **In the project (`.iridis/`).** Shared through git by accident; the workspace keeps
  per-user state in the data dir already (window layout, trust).
- **Pin only the node, not its subtree.** Dragging a supervisor should move what it
  supervises; otherwise its children's edges stretch across the graph.
