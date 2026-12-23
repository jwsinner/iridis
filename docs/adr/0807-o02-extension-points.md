# 0807 — How O-02 attaches suspects and fixes without reshaping entries

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** O-02

## Context
O-02 (Go to Suspect, quick fixes) builds on these entries. It needs to attach a suspect
location and fixes to an entry and draw them, without changing the entry model or the
recogniser.

## Decision
- Entries have stable `EntryId`s (monotonic `u32`, never reused, survive trimming of
  others). O-02 keeps **side tables keyed by `EntryId`** (suspects, fixes, their state)
  outside `Entry`.
- What O-02 reads is already structured: `ErrorInfo { module, message, location,
  diagnostic }`, `FrameAt { frame, side, offset }` with `first_project_frame`, compile
  cascades, the explanation (`display::explanation`, N-01's `Explanation::fixes`).
- Rows: new `RowKind` variants can be added after the existing ones (`Explain` is the
  pattern: the `explains` callback decides whether the row exists).

## Alternatives considered
- **Optional `suspect` and `fixes` fields on `Entry` now.** Rejected: unused fields in a
  hot structure, and O-02's types are not designed yet.

## Why
O-02 can start without touching ide-output's recogniser.
