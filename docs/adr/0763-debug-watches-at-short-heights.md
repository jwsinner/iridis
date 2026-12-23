# 0763 — Debug panel tab bodies at short heights: the empty state fits its box (full, or one row with the text in a tooltip), the body clips, and the Watches field sits under a divider

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-14, under spec §13.0 · **Tickets:** DBG-14 · **Related:** ADRs 0451 (tokens), 0552 (Debug panel layout), 0652

## Context
DBG-13 left this open: "In a short Watches panel, the empty state and the rows overlap
the input." The dock's default height is 220 px and its minimum is 96 px
(`size::DOCK`, `DOCK_RANGE`). The ticket asks for the U-01 bar at the minimum height, in
both themes.

## Research
- **The empty state.** `ui::empty_state` is an icon, a title and up to three lines of text,
  with 32 px of padding: about 190 px tall at the column's width. It is centred in a
  `size_full` box. In the Watches tab at the default dock height, that box is about 35 px
  tall. The content stayed full size and spilled out above and below, over the tab strip
  and the "Add a watch" field. Nothing clipped it.
- **The rows.** The list is a `uniform_list`, so it clips its rows. But the last visible row
  was cut flush against the field's top edge, with no gap or line between them. In
  DBG-05's screenshot (`dbg05-watches-dark.png`), the row
  `Shop.Catalog.list_products` runs into the field.
- **The other tabs** (Variables, Breakpoints, Console, Mailbox, Callers, History) use the
  same empty state in the same box.
- **Layout without measuring.** CSS-style flex layout (Taffy) has no container queries.
  Choosing between two forms needs the box's height, which is known only after layout. In
  GPUI, a `canvas` child gets its bounds at prepaint, and the view can redraw with them.
  IntelliJ and Xcode use a single grey line ("No watches") in short tool windows.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Measure the box and the full content (two `canvas` elements); full when it fits, else one row (title + short hint, the full text as a tooltip); clip the body; a divider above the Watches field** | Two prepaint callbacks per frame for a visible empty state; at most one extra frame when the choice flips | — | Full empty state when there is room, a tidy one-liner otherwise; never overlaps | A one-frame flip on resize |
| B. Clip only (`overflow_hidden`) | Free | — | A centred block cut at the top and bottom (icon or text half shown) | — |
| C. A fixed height threshold | Free | — | Wrong when the column is narrow (the text wraps to more lines) or the font size changes | — |
| D. Always the one-row form in tab bodies | Free | — | Loses the full empty state in a tall panel (U-01's style everywhere else) | — |

## Decision
**A.**
- The design module gains `ui::empty_state_content` (the full content at its own size;
  `empty_state` now centres it) and `ui::empty_state_row` (icon, title and a hint on one
  row, cut to fit).
- `DebugPanel::fitted_empty` draws the full form while `need ≤ space`, measured from the
  last layout. Otherwise it draws the row, with the full text in its tooltip. When the
  newly measured heights flip the choice, it notifies once, after the frame
  (`cx.defer`). Every tab body empty state uses it.
- The tab body container clips (`overflow_hidden`). The Watches list clips. The Watches
  field (and the "why evaluation is blocked" line) sits under a 1 px divider in the
  border colour, so rows scroll under a line, not into the field.

## Consequences
- Checked in the real app (debug build with gpui-kit's driver, Xvfb, Docker
  `iridis-linux-run:spike`), dark and light themes, the Watches tab empty and with four
  watches, at the dock's default 220 px, at 140 px and at the 96 px minimum:
  - At 220 px, the empty Watches tab is one centred row ("No Watches · Add an
    expression below") and the field is intact. The rows end at the divider.
  - At 140 px, the tab strip and the console field are whole. The body has no room
    and draws nothing.
  - At 96 px, the panel shows its toolbar and column headers, cut cleanly at the
    status bar.
  - In a tall dock, the full empty state shows.
- Nothing draws over another element at any height.

## How to overrule
Choose B: replace `fitted_empty` with `ui::empty_state` and keep the clipping and the
divider.
