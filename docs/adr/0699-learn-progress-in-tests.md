# 0699 — Learn Elixir progress is a strip at the top of TESTS, computed with the navigator's aggregation

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0270, 0691

## Context
"The test cockpit shows progress (e.g. '3 of 8 solved')."

## Decision
- **When it shows.** The strip appears when the catalog has the first exercise's test
  file (`test/exercises/01_patterns_test.exs`) in some app. It is computed in
  `TestsNav::recompute`, the pass that already aggregates statuses: one walk over the
  test nodes per catalog change, at most once per frame.
- **States.** An exercise is solved when its file's tests all have results and all
  passed. It is unsolved when any failed, and not run otherwise
  (`ide_mix::new_project::learn::progress`).
- **The strip** shows a graduation-cap icon, "Learn Elixir", "N of M solved" (green
  "All M solved" when done) and a thin bar. Clicking it shows or hides the exercise list.
- **The list** has one row per exercise: a state icon, "N. Title" (the next one in
  bold), and links to the guide and the reference. A click opens the file to edit.

## Alternatives considered
- **A separate "Learn" panel.** Rejected: another place to look. The tests are where the
  progress is made.
- **Counting tests rather than exercises.** Rejected: "14 of 21 tests" says less than
  "3 of 8 solved".
