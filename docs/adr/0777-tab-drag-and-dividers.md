# 0777 — Tab drag: drop on a tab or the strip to move, on a group's edge band to split; zones light up with a half-group preview

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0770, 0773

## Context
Split by dragging a tab to an edge; move a tab between groups; the polish bar asks for a
drop-zone highlight and divider hover and drag affordances.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Compute the zone from the pointer in `on_drag_move` and paint one overlay | a listener per mouse move | own hit testing | one overlay | — |
| B. While a tab drag is active, each group draws five absolute bands (middle and four edges, a quarter of the group deep); each band holds a preview child that becomes visible with `group_drag_over`: half the group for an edge, a framed tint for the middle; `on_drop` on each band, on each tab and on the strip's empty end | elements exist only during a drag | GPUI's own drag-over styling; no geometry code | the preview shows exactly where the new group goes (VS Code, IntelliJ) | none found |

## Decision
B. The dragged tab follows the pointer as a raised chip with its file icon and name.
Dropping on a tab inserts before it, on the strip's end appends; dropping into the
group's middle moves it there; an edge creates a group on that side. Dropping a group's only
tab on its own edge does nothing. Dividers use gpui-kit's `resize_handle` (hairline at
rest; a pill on hover, press and drag) and a column/row resize cursor; double-click evens
out the split.

## Reasoning
3. UI polish: the preview answers "what will happen" before the drop.
