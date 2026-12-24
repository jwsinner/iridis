# 1183 — A recovery folder being claimed is never taken as dead

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 4) · **Related:** ADR 1075

## Context
Each Iridis claims `<data>/recovery/run-<pid>-<n>/` by creating the folder and then creating
and locking its `owner.lock` (ADR 1075). Triage, in every starting Iridis, took a `run-*`
folder as dead when its lock could be taken, or when `owner.lock` was missing ("died between
creating the folder and its lock file"). Between the claim's two steps a second Iridis
starting at the same moment could see the folder without its lock file and remove it. The
claim's open then failed ("No such file or directory"), so the first Iridis ran without
recovery snapshots. Had the order been the other way round, the triage would have removed the
lock file of a live folder.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Triage creates a missing lock file and locks it itself; the claim moves to the next name when its lock is taken or its folder is gone; triage removes the lock file while still holding it** | Nothing measurable | No new files or states | — | None found: whoever locks first owns the folder |
| B. Create the folder under a temporary name with its lock, then rename it to `run-*` | One rename | Simple on Unix | — | Windows refuses to rename a folder holding an open file |
| C. A grace period: a folder without a lock file younger than a minute is skipped | Free | Small | — | A timing rule; a slow disk or a suspended process can pass it |

## Decision
**A.**
- `dead_folders` opens `owner.lock` with `create(true)` and tries its lock. A missing file is
  created and locked there, so a claim racing with it finds the lock taken.
- `claim` continues with the next name when the lock is taken (a triage holds it and will
  remove the folder), when the folder is gone (`NotFound`), or when its lock file vanished
  just before it locked it.
- Triage removes an emptied folder's `owner.lock` and the folder before it lets go of the
  lock.

## Tests
`crates/ide-ui/src/recovery.rs::a_folder_being_claimed_is_not_taken` runs a triage between
the claim's folder and its lock (`claim_with`'s test hook), then checks that the claim
succeeds, its snapshot is written, and a later triage leaves it alone. It failed on main: "the
claim survives a triage in the middle: Os { code: 2, kind: NotFound, message: "No such file or
directory" }".
