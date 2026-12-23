# 1004 — A refactoring that moves files, and its undo, re-read the folders it changed at once

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch D, under spec §13.0 · **Tickets:** C-19, F-03a · **Related:** ADRs 0142–0143 (watcher debounce and storms)

## Context
F-03a left this open: after Undo of a module rename, Go to File listed the old path for
about a second (the debug build under Xvfb at load ~50). Go to File lists the file tree,
and its list is a snapshot taken when the picker opens. After a refactoring the tree
learned of the move only from the file watcher. The watcher flushes 50 ms after the last
event and at most 300 ms after the first (ADR 0142). The batch then goes through the
tree's thread, the tree is published, and the list is rebuilt off the UI thread. A rename
writes every file that names the module, often dozens, each through a temporary file and
a rename. File operations made from the Files view already skip the watcher's part by
asking the tree to re-read the changed folders (`refresh_dirs`). Refactor apply and undo
did not.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. After apply and after undo, re-read (shallow) every folder on the path to each moved file's old and new place, outermost first** | a few `read_dir` calls on the tree's thread | the tree changes as soon as the files are written, not after the watcher's batch | — | none: the watcher's own batch still follows |
| B. Patch Go to File's list on the UI thread | — | a second copy of the tree's logic | — | the file tree would still lag |
| C. Shorten the watcher's debounce | more batches for every tool that writes many files | — | — | regresses ADR 0142 |

## Decision
A (`refactor/workspace_glue.rs`: `moved_dirs`, then `Workspace::refresh_dirs`).
Outermost first, so a folder the move created is in the tree before it is read itself.

## Consequences
- Unit test `a_move_refreshes_both_folders_outermost_first`.
- The C-19 journey (`big-project`) now uses Go to File right after Undo, from another
  file first so that a stale list cannot pass by leaving the tab as it was. The old
  comment said Go to File was avoided there because its list lagged.
- Generators' Apply and Undo write new files without moving them. The watcher picks
  them up as before.

## How to overrule
Remove the two `refresh_dirs(&moved_dirs(..))` calls.
