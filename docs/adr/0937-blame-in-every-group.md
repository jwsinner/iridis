# 0937 — Blame shows in every group that shows a blamed file

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** hardening A item 5, C-09b, B-08 · **Related:** ADRs 0773 (cached group views), 0815 (blame and its budget), 0938

## Context
C-09b's blame column was attached to the active tab's editor. When B-08 moved editor
rendering into `editor/split.rs::render_group`, the merge kept the column on the focused
group only. A mirror of the same file in another group showed no blame: the C-09b merge
note calls this a known gap. The item asks for blame in every group that shows a blamed
file, with one blame per file shared between the groups, no extra git runs and no added
cost on the typing path.

What the code already had:
- The blame (`TabBlame`: the parsed `git blame`, the commit labels and one row index per
  buffer line) lives on the **document's tab**, not on a view. Edits splice its rows in
  `blame_follow_edits`, once per document.
- Each group draws its views from that document. The owner's view is an `EditorState`, and
  each mirror has its own `EditorState`, with its own scroll and row positions (B-08).
- The column is painted after the editor from **that editor's own row positions in the same
  frame**, and only the visible rows are shaped. It reads, it never computes.

## Decision
- `blame_inset(ix, …)` and `blame_column(ix, view, cx)` take the document index and the
  view's `EditorState` instead of "the active tab". `render_group` calls them for the
  focused group (as before) **and** for mirrors. Each column paints from its own view's
  rows and scroll, so two groups scrolled apart show their own lines' blame.
- **One blame per file**: the column reads the document's `TabBlame`. No git run is added:
  showing a file in a second group does not blame it again, and Toggle Blame still blames
  once per document.
- **Hover is per view**: `hover` stores the view's `EntityId` with the row. A card shows
  only in the view under the pointer, and leaving one view does not clear another's. A
  click opens the commit of the row in the view that was clicked.
- **Typing path**: nothing new runs per keystroke. Rows are still spliced once per edit per
  document. Mirrors already re-render on each keystroke of the owner (ADR 0773), and their
  column adds the same visible-rows paint that the focused group has. See ADR 0938 for the
  measurement.

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Column per view over the document's blame (chosen)** | one git run per file; per frame, the visible rows of each view that shows it | two parameters instead of "active"; hover keyed by view | blame wherever the file is shown, aligned with each view's scroll |
| Blame per view (each mirror runs and keeps its own) | a git run per view; rows spliced per view per edit | simple to wire | same look; wasteful, and views can disagree while one is in flight |
| Blame in the focused group only (as before) | cheapest | none | a gap that B-08's split users hit at once |
| Show the column in mirrors but follow the owner's scroll | same as chosen | the same | wrong lines whenever the groups are scrolled apart |

## Consequences
- Screenshots: `docs/demo/img/ha-blame-groups-{dark,light}.png`. They show the file in two
  groups scrolled apart, each with its column, and a hover card in one of them.
- Toggle Blame, save and commit refresh the one blame. Every view repaints with it.
- A mirror's column hover card and click work even though the mirror's editor is not
  focused. Hover over the editor text itself is still focused-group-only (B-08).
