# 0770 — Editor groups: a split tree of fractions, drawn with flex bases and the kit's divider handle

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0771, 0773, 0777

## Context
B-08 asks for split right and split down, resizable dividers, and a session restore that
brings back the groups and their sizes. Groups can nest (split right, then split the right
one down). gpui-kit has `ResizablePanelGroup` (h/v) with its own resize state.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Nested `ResizablePanelGroup`s, one per split | the kit keeps pixel sizes per panel; a nested group is a new state entity per split | sizes live in the kit, so the session must read them back from its state | the kit's handle | sizes are pixels: a restore into another window size starts at the wrong split and jumps once the kit measures |
| B. Own tree: `Node::Leaf(id)` or `Node::Split { axis, children: [(fraction, node)] }`; each child a flex item with `flex_basis(relative(f))`; gpui-kit's standalone `resize_handle` on each boundary | no state entities; one `Vec` walk per render | pure, unit-tested module (`editor/groups.rs`): split, remove with flatten, neighbour, resize, equalize, encode/decode | the same hover/press/drag pill as every other divider in the app | none found |
| C. A grid (rows × columns) | simplest | — | cannot express "split the right half down" | does not meet the scope |

## Decision
B.
- `editor/groups.rs` is pure: no GPUI. `Layout::split(target, dir, new)` puts a new group
  beside `target`, taking half of its share; splitting along the parent's axis adds a
  sibling instead of nesting. `remove` flattens single-child splits and merges a child
  split with the same axis into its parent, so the tree stays minimal.
- `neighbor(from, dir)` uses the groups' rectangles in the unit square (of the groups
  touching that edge, the one sharing most of it; ties go to the nearest centre), so
  Ctrl+K arrows and `<C-w>hjkl` move the way the eye expects in nested layouts.
- A divider drag moves one boundary only (`resize(path, boundary, at, min)`); the minimum
  is 120 px in the split's current size (`MIN_GROUP`). Double-clicking a divider evens out
  that split; Reset Group Sizes (`<C-w>=`) evens out all of them.
- Group ids are small integers allocated per session; the reading order (depth-first)
  numbers groups for Ctrl+1/2/3 and the session.

## Reasoning
1. Performance: the tree is a few nodes; a render walks it once. Fractions resolve in
   layout, so the first frame of a restore already has the saved proportions in any window
   size.
2. Developer experience: all the geometry is unit-tested without a window.
3. UI polish: the kit's handle is the app's divider everywhere else (docks), with its
   hover and drag states.

## Consequences
- `ResizablePanelGroup` is not used for editor groups. A future maximise-group (zen) can be
  a flag on the tree.
