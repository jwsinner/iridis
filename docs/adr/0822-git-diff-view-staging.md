# 0822 — The diff view stages: a +/− marker per hunk in the gutter, "Stage/Unstage/Discard Selected Lines" for a selection, refreshed after each write; commit diffs in the same view with a header

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0221, 0813, 0820, 0824

## Context
"Stage/unstage files and hunks (and lines from the diff view)." C-09's diff view
(gpui-component's `Diff`) shows the index → working copy, `HEAD` → index or a disk conflict.

## Research
- gpui-component's `Diff` (gpui-kit 1.0.0) offers `gutter_markers` with a render callback,
  selection events (`DiffEvent::SelectionChanged`/`SelectionEnded` with a
  `DiffLineRange { side, start, end_side, end }`), `scroll_to_file` and `top_visible_line`.
  No fork needed.
- VS Code and IntelliJ put a stage/revert action per hunk in the gutter or on hover, and
  "Stage Selected Ranges" for a selection. GitHub Desktop toggles lines by clicking.
- A selection maps to diff lines on its side (`selection_of`): on the old side the
  removed lines, on the new side the added lines, context lines change nothing.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Hunk gutter marker (+ to stage, − to unstage); selection → toolbar buttons; Discard asks first; the view re-reads after each write and keeps its scroll** | Markers only for visible rows | One click per hunk; any lines by selecting | Like IntelliJ | — |
| B. Checkbox per line (GitHub Desktop) | A widget per line | Tedious for hunks | Busy gutter | — |
| C. Only whole hunks | — | No line staging | — | Ticket asks for lines |

## Decision
**A.** `diff_view` emits `DiffViewEvent::Apply { op, path, diff, sel }`; the workspace runs
ADR 0813's selection write and recomputes the view (scroll position kept with
`top_visible_line`). Unstaged diffs offer Stage and Discard, staged diffs Unstage; a
commit's diff (`Kind::Commit`) has none and shows a header (short id, author, date, age),
the message body under it, Copy SHA and Copy as Patch.

## Consequences
- Selecting lines across hunks works (each hunk's chosen lines).
- A stale diff (the file changed meanwhile) is refused and refreshed (ADR 0813).
- Unit test `diff_view::tests::a_selection_takes_the_lines_it_covers`.

## How to overrule
Gutter markers are one callback; the toolbar buttons are three.
