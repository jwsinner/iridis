# 1182 — An Undo of Move to Trash that cannot restore an item keeps it undoable, with its kept tabs

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 3) · **Related:** ADRs 1092, 1093, 1180

## Context
Undo of a Move to Trash (or of a Git Discard's trashed files) takes the newest entry off the
stack, restores each item and reopens its kept tabs (ADR 1092). When a restore failed (a
folder made read-only, a full disk, a trash on a drive that went away), the entry was gone
anyway: "Could not restore money.ex: …", no Undo left, and the item's kept tabs stayed kept
with no expiry, so their text was dropped at quit (ADR 1180 now keeps it). The same happened
to a tab that `unpark` leaves kept because its path is open in another tab again.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The items that failed become a new undoable entry with their kept tabs and a fresh window; tabs that can't come back close as an ended window's do (text kept)** | Nothing measurable | A few lines in `restored` | "Could not restore money.ex: …. Undo tries again", with Undo on the notice | — |
| B. Put the whole entry back | — | Restored items would be restored twice | — | A second Undo fails on the items already back |
| C. Leave it (main) | — | — | — | Tabs kept forever, text lost at quit |

## Decision
**A.** In `Workspace::restored`:
- each item whose restore failed (other than "no longer in the Trash", which reopens the tabs
  marked deleted, and "the path is taken", which asks) is collected;
- the kept tabs still kept under those items go with them into a new entry
  (`push_deleted`), with its own Undo window; the notice ends "Undo tries again" and carries
  the Undo action;
- any other tab still kept (its path is open again) is closed as an ended window's are
  (`discard_parked`): its unsaved text is held for recovery and the user is told (ADR 1180).

## Tests
The GUI journey `trash-undo` step 5: unsaved text, Del, the folder made read-only, Ctrl+Z:
the delete stays undoable with its dirty kept tab; the folder made writable again, Ctrl+Z
restores it with the text. On main it failed: "a failed restore lost its Undo: undoable 0,
parked [money.ex, dirty]".
