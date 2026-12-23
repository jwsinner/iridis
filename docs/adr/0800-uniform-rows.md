# 0800 — The view is a flat list of uniform rows, laid out incrementally at the tail

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0342 (console list), ADR 0790

## Context
Cards, folded traces, request groups and open term trees must scroll as one list at
50,000 lines without frame drops. GPUI's `uniform_list` lays out only visible rows if they
all have one height.

## Decision
- `rows::Rows` flattens the model into `Row { entry, depth, kind }` (Head, Marker, Line,
  Reason, Frame, Folded, Term, TermRow, Queries, NPlusOne, Explain, Changeset), one row
  height (20 px). A card is a run of rows sharing an accent bar and tint.
- `Rows::update` appends the rows of new entries and rebuilds only the tail entry's rows as
  it grows. It rebuilds everything when the filter or expansion changes, entries were
  trimmed, or a child joined a group before the tail.
- Defaults (`default_open`): crash cards, exceptions, test failures and compile errors are
  open; requests, queries, supervisor reports and "Processing" lines are one row; Logger
  messages of more than four lines are one row until opened.

## Alternatives considered
- **Variable-height cards (`list`).** Rejected: measures every item; at 50k entries the
  scroll position needs all heights.
- **Re-flatten everything on each batch.** Rejected: O(n) per frame in a flood.

## Why
The draw cost is the visible rows only; the bench lays out 50k lines' rows in ~25 ms
total including recognition.
