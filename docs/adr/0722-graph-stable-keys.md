# 0722 — Stable node keys: application and child-ID paths; relayout only when the structure changes

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06

## Context
"Stable between refreshes: new and exited nodes animate, nothing else jumps." Pins are
"keyed by application and child ID, not PID". A restarted child gets a new PID but is
the same child.

## Decision
- **Keys.** A node's key is an FNV-1a hash of its parent's key and its own part:
  `app:<name>` for an application, `top` for its top supervisor, the child ID for a
  supervised child. A restarted child keeps its key. Children with no ID of their own
  (`:undefined`: a DynamicSupervisor's) are keyed by PID: they are different processes
  after a restart, so they are new nodes, and they cannot be pinned.
- **Structure hash.** The model hashes the keys and parents in order. A refresh always
  rebuilds the model (cheap: one pass over the tree), but the layout runs only when the
  hash changed. A refresh that changes only states, PIDs or restart counts moves nothing.
- **Animation.** When the structure changes, every surviving node moves from where it was
  drawn to its new place over 260 ms (ease out); new nodes fade in at their places;
  nodes that left fade out where they were (ghost cards). The animation asks for frames
  only while it runs.
- **View state by key.** Collapsed nodes, open pages of groups, the focused subtree and
  the selection are kept by key, so they survive refreshes and restarts.

## Alternatives considered
- **Keys by tree node ID.** The tree's IDs are per model; they do not survive a new run.
- **Keys by PID.** Every restart would be a new node, and pins would be lost.
- **Relayout on every refresh, diffing positions.** Same result at the cost of a layout
  per refresh; the hash makes the common case (nothing structural changed) free.
