# 0322 — Change markers: gutter decoration strip and overview ruler, updated per edit, recomputed off-thread; click opens the diff at the hunk

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** C-09 GUI (`crates/ide-git/README.md` checklist steps 8–9, hunk navigation)

## Context
Open tabs show added, modified and deleted lines against the index (VC-01). ide-git's
`LineMarkers` keeps hunks current per edit in O(edit) (zero allocations, `tests/allocs.rs`)
and asks for a full recompute when an edit is too large to patch (`needs_recompute`).
The editor (gpui-base, Apache-2.0) offers `GutterDecorationCollection` (a strip before the
line numbers, ranges tracked through edits by the editor itself), the overview ruler with
lanes, and a separate icons column already owned by diagnostics and the test markers.

## Research
- Repainting markers through a `LineDecorationProvider` would compete with the icons
  column (one provider's icons per row) and would recompute per frame.
- `GutterDecorationCollection` ranges move with edits inside the editor, so between
  `LineMarkers` updates the bars stay on the right lines; pushing only when the hunk list
  changed keeps per-keystroke cost at the `LineMarkers::update` call.
- VS Code: bars in the gutter strip (green added, blue modified, red triangle deleted),
  overview-ruler marks on the left lane, Alt+F5 / Shift+Alt+F5 "Go to Next/Previous
  Change", clicking a bar opens an inline peek diff. JetBrains: same colours, click opens
  a popup diff.
- Hover popups over the strip are not exposed by gpui-base 1.0.0's gutter hit API; a click
  (`InputHitArea::Gutter { column: Decorations }`) is.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Decoration strip + ruler (left lane); `LineMarkers::update` per edit, push to the collections only when hunks change; full diff on the background executor with a version check; click → diff view at the hunk** | O(edit) per keystroke; one background diff when needed | Uses the editor's own range tracking | VS Code colours and keys | No hover peek (click instead) |
| B. Provider-painted marks per frame | Per-frame work per visible row | Fights the icons column | Same look | — |
| C. Recompute the whole diff per edit | O(file) per keystroke | Simple | Same | Breaks `edit.input` on large files |

## Decision
Option A. `editor/git_marks.rs`: per tab `GitMarks { base_id, markers, gutter, ruler,
shown, computing }`. The base (`read_base(Index)`) is read off-thread when a tab opens and
when a status says `bases_changed`; untracked/missing/binary bases show nothing. Initial
and full diffs run in the background on an O(1) rope clone and are installed only if the
document version did not move (else re-run). Added: green bar over the rows; modified:
blue; deleted: a red boundary mark at the following line's start. Ruler marks in the left
lane. Clicking the strip opens the diff view scrolled to the hunk. "Go to Next Change"
(Alt+F5) and "Go to Previous Change" (Shift+Alt+F5) wrap around.

## Reasoning
1. **Performance.** Keystroke cost is `LineMarkers::update` (measured in ide-git's
   benches) plus nothing when hunks are unchanged; `edit.input` unchanged (docs/perf/c-gui.md).
2. **Developer experience.** One file; the editor owns range movement.
3. **UI polish.** Familiar colours and keys; the ruler shows changes in long files.

## Consequences
- No hover peek; the diff view is one click away. Revisit if gpui-base exposes gutter hover.

## How to overrule
Paint with a `LineDecorationProvider` (B), or drop the click handler in `gutter_press`.
