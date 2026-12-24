# 1252 — A rename reported while a tab's disk read is in flight is followed once it lands

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch X, under spec §13.0 · **Tickets:** hardening X (review of batches V and W, finding 2) · **Amends:** ADR 1240 · **Related:** ADRs 0143, 1110

## Context
A watcher batch that renames an open file (`FsChange::Renamed`, as `git mv` or a rename by
another program gives) builds the tab's disk check with `moved`: when the check finds the
old name gone, the tab follows the new one. ADR 1240 then kept at most one read per tab in
flight; a check asked for meanwhile set only `again`, and the deferred check was rebuilt
with no batch, so the rename was lost. A check carrying the rename whose result was dropped
for a newer read, or put off by a save in flight, lost it the same way. Then the tab said
"account.ex was deleted on disk; saving recreates it", never followed the new name, and
Ctrl+S wrote the old name back beside the new one.

## Decision
The tab's `DiskRead` keeps a pending rename (`moved`). It is set when a check carrying one
is held back by a read in flight, dropped for a newer read, or put off by a save; and when
a batch renames a tab whose save is in flight. `checks_for` uses it when its batch has no
rename for the tab. It is cleared when a check's readable result is applied.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep the pending rename on the tab (chosen)** | One `Option<PathBuf>` per tab | The tab follows the file | — | — |
| B. Keep the whole deferred batch | Holds every change of the batch | — | — | More memory and the same result |
| C. Detect renames by content when the old name is gone | A scan of the folder | — | — | Guesses; two copies of a file confuse it |

## Tests
- Journey `rename-during-read`: `account.ex` is open and clean; another program changes it
  and its reread is held (`IRIDIS_JOURNEY_RELOAD_GATE`); the file is renamed to
  `account_moved.ex` while the read is held; the gate opens. The tab follows the rename,
  holds the other program's text, and a save writes `account_moved.ex` and does not
  recreate `account.ex`. With main's editor swapped back in it failed: "the tab follows
  the rename: not reached within 60 s", the tab still on `account.ex`, deleted on disk.
