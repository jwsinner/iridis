# 0806 — Filters, "since last save" markers, Show Only New, Pause and Follow

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0800, C-10

## Context
The ticket asks to filter by level, application, errors only and text; a "since last save"
marker after each recompile with "Show only new"; pause and follow.

## Decision
- `Filter { min_level, errors_only, application, query, only_new }`. A group passes if any
  of its members passes (a request with an error shows under Errors Only). The query is a
  case-insensitive search over the raw text. Application comes from handler metadata or
  the entry's project frames.
- Markers: one at each "Compiling N files" ("Recompiled") and one on every editor save
  ("Saved"); consecutive markers with nothing between collapse to the newest. Show Only
  New hides entries before the last marker.
- Pause freezes the rows (the model keeps recognising; "N new" shows how many arrived);
  Resume lays out and follows. Follow sticks to the end until the user scrolls up.

## Alternatives considered
- **Pause by stopping the feed.** Rejected: the console's buffer could drop lines while
  paused.

## Why
Nothing is lost while paused, and filters are a relayout, not a re-recognition.
