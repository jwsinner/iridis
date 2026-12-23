# 0863 — Fixes are previewed, applied as one edit per buffer, never automatically

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0547 (C-19 preview), 0852

## Decision
- Taking an edit fix opens **FixPreview** in the editor area: the title, its badge and
  why, "Why it works" (N-01's explanation), C-19's file rows and one unified diff (made on
  a worker), Cancel and **Apply Fix** (Enter applies, Escape cancels).
- **Apply** checks every file first: an open buffer must hold exactly the text the fix was
  made on, a closed file's bytes on disk likewise; otherwise nothing changes and the
  preview says which file moved on. Closed files are opened, then each buffer takes its
  edits as **one editor edit** (one replace over the edits' span), so one Ctrl/Cmd+Z undoes
  it. Files are not saved: the user saves, as after any edit.
- A command fix (Get Dependencies, Run Pending Migrations) runs through the job queue
  like the palette's, trusted folders only; Add Dependency opens C-12's previewed package
  view; Show the Repo Configuration opens the file at the line.
- Nothing is applied without Apply, including Expert's preferred actions.

## Consequences
- The gated corpus test applies each library case's fix in a scratch copy: all 22 compile
  or make the failing test pass, and undoing gives the original bytes (ADR 0864).
