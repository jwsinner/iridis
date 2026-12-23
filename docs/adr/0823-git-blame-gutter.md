# 0823 — Blame in the editor: a 232 px column left of the line numbers, painted on a canvas from the editor's own row layout, one label per run of lines, an age bar, a hover card, click for the commit; edits follow without a process

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0815, 0824

## Context
"Blame: toggleable gutter or inline annotation with author, date, summary; click to see
the commit's diff." The editor is gpui-kit's `EditorState`; Iridis cannot change its
gutter, and B-08 (split editors) is changing `editor/` at the same time.

## Research
- **IntelliJ "Annotate"**: a column left of the line numbers, date + author per line,
  coloured by age, hover for the full message, click for the commit. **VS Code / GitLens**:
  end-of-line ghost text for the cursor line, or a full-file blame gutter. **Xcode**:
  an "Authors" sidebar.
- **What the editor exposes**: `row_bounds(row)`, `visible_row_range()`, `line_height()`,
  `scroll_by_y_f64`, all from the frame being painted. A canvas painted after the editor
  in the same parent reads the same frame's layout, so the column cannot lag a scroll.
- **Cost**: painting only visible rows, one shaped line per run of rows from the same
  commit (not per row): 40 visible rows ≈ 10 runs ≈ 10 `shape_line` calls per frame.
- **Edits**: the blame is for the text at blame time. Each edit splices the row map
  (`blame_follow_edits`): inserted rows become "edited", deleted ones go; a save blames
  again (with the buffer if still dirty). No process per keystroke.
- **Inline end-of-line annotation** would need ghost text inside the editor's line layout
  (gpui-kit has inline completion ghost lines, not end-of-line text). Left for later.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Column left of the editor (padding inset), canvas painted from `row_bounds`; label per run ("date · author"), age bar (5 heat colours), hover card (id, author, date, summary), click → commit view** | Visible runs only; no layout of its own | Toggle per file; follows edits | IntelliJ-like | 232 px less code width while shown |
| B. End-of-line annotation for the cursor line | Cheap | One line at a time | GitLens-like | Needs editor support |
| C. A separate list beside the editor | Its own scroll | Scroll sync bugs | Misaligned rows | — |

## Decision
**A.** `editor/blame.rs` (state per tab) and `git_ui/blame.rs` (labels: `date(t, tz)` in the
author's own time zone, `ago`, age bucket). The editor's parent is `relative`; the editor
gets `pl(232 px)` while blame is shown, and an absolutely positioned column (inset at the
top-left corner) paints on top. Scroll-wheel over the column scrolls the editor. Lines not
committed (in git's answer or edited since) show "Not Committed Yet" with a warning bar.
Toggle Blame shows/hides; Blame Line opens the cursor line's commit.

## Consequences
- The first screenshots showed the column missing: an absolute box without insets sat
  under the editor in the flow (y = 834 px). Fixed by `top_0().left_0()`; the screenshots
  in `docs/demo/img/c09b-blame-*.png` show the result.
- Inline end-of-line blame is listed as not landed.

## How to overrule
`BLAME_W` and the label format are constants in `editor/blame.rs` / `git_ui/blame.rs`.
