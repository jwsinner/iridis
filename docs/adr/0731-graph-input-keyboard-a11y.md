# 0731 — Graph input: wheel, trackpad and pinch; keys along the tree; tree items for assistive tech

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** F-03a, ADR 0622, ADR 0700

## Context
"Pan, zoom (wheel, trackpad pinch, keys), minimap … keyboard: arrows along the tree,
Enter opens the inspector, `/` searches; nodes have accessibility roles and labels like
F-03a rows."

## Decision
- **Pointer.** Drag the background to pan, drag a card to move (and pin) it, click to
  select, double-click a worker to inspect it (a supervisor: expand or collapse it),
  double-click the background to fit. Right-click opens the context menu for the node
  under the pointer.
- **Wheel and trackpad.** A trackpad's scroll (pixel deltas) pans, as in Figma and
  Xcode's canvas; a mouse wheel (line deltas) zooms at the pointer, as in maps; with
  Ctrl or Cmd either zooms; a pinch zooms at its centre. Shift turns a wheel's vertical
  pan sideways.
- **Keys** (context `RuntimeGraph`): arrows move along the tree mapped to the
  orientation (left to right: ← parent, → first child, ↑↓ siblings; top down: the
  same turned), → on a collapsed supervisor opens it; Enter inspects; Space expands or
  collapses; `/` focuses search; `+`/`=` and `-` zoom; `0` fits; `F` focuses the
  selected subtree; Escape clears the search, then the focus, then the selection, then
  closes the view; Ctrl/Cmd+C copies the PID. The keys show in Keys for This View
  (ADR 0700) like every binding.
- **Accessibility.** The canvas is a `Tree`; the cards in view (at most 400, the
  selection first) are synthetic `TreeItem` children with a label ("OtpLab.Config,
  <0.215.0>, restarted 2 times"), level, expanded state and bounds; the selection is the
  active descendant. Toolbar controls are buttons and tabs with labels (ADR 0622).

## Alternatives considered
- **Wheel always zooms.** Trackpad users then cannot pan without dragging.
- **Arrow keys by screen geometry** (nearest card in that direction). Harder to predict
  in a tree with groups; moving along the tree is what the list does too.
- **An accessibility node per graph node.** 10,000 nodes in the tree every frame; the
  view's cards are what can be acted on, and the tree list remains for a full reading.
