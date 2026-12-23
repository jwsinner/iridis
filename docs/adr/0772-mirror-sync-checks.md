# 0772 — No lost edits between views: per-edit length check, rope comparison at the typing pause, resync on mismatch

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0001, 0771

## Context
The acceptance asks that two views of one file stay in sync on every edit, with no lost
edits, under ADR 0001's checks (the document store's text is compared with the editor's).
Mirrors (ADR 0771) receive the owner's edits as replays; a missed or misapplied replay would
show stale text in the other group.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Trust the replay | free | — | — | a silent divergence |
| B. Compare whole ropes after every edit | O(n) per keystroke per mirror | — | — | breaks `edit.input` on 50k-line files |
| C. After every edit, compare lengths with the event's final rope (O(1)); at the typing pause (the same pause the parse and diagnostics use), compare ropes (chunked, early exit); on any mismatch, log an error and resync the mirror from the owner keeping its view | O(1) per keystroke; one compare per pause | one place (`mirror_edits`, `check_mirrors`, `resync_mirrors`) | a resync keeps cursor and scroll | none |

## Decision
C.
- The length check uses the length of the event's last rope (`ev.edits().last()`), not the
  owner's current text, so a burst of events delivered together is checked against each
  event's own result.
- A reload from disk (`apply_reload`) replaces the owner's text without an edit event; it
  resyncs the mirrors explicitly.
- A resync is logged at error level: it means a bug, and the logs are in Export
  Diagnostics.

## Reasoning
1. Performance: nothing per keystroke beyond the replay itself.
2. Developer experience: a divergence is visible in the log, with the file name.
3. UI polish: the mirror never shows stale text past the pause.

## Consequences
- The paired perf run with three views of one file (ADR 0784) counts resyncs and compares
  the final texts; both must be zero and equal.
