# 1079 — Open files are checked again on focus; a replaced file outside the tree stays watched

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (VSC-08, JB-11) · **Related:** ADRs 0320, 1072, 1073

## Context
External changes reach an open document through the file watcher (ide-fs, B-06). Two gaps:

- **VSC-08.** A file open from *outside* the project tree (a dotfile, a dependency's source
  outside `deps/`) is watched on its own, by inode on Linux (inotify watches inodes). An
  atomic replace (another editor, `git checkout`, a formatter writing a temp and renaming)
  gives the path a new inode. The watch stays on the old one, and every later change is
  missed: the second replace was never reported (the new test fails on main with
  "replace 2 was not reported").
- **JB-11.** Network mounts, some FUSE file systems, VM shares and WSL paths send no events
  at all. A file changed there was never noticed while Iridis had it open, so the next save
  hit a conflict (or, with JB-04, silently overwrote it).

## Research
- **VS Code** re-checks open files' stats when the window gains focus
  (`files.refreshOnFocus` in its text file model) and polls where watching fails.
- **IntelliJ** synchronises files on frame activation ("Synchronize files on frame or
  editor tab activation", on by default).
- **Vim** runs `:checktime` on `FocusGained` when `autoread` is set; Neovim does by default.
- **inotify** watches an inode. A rename over the path drops the watch with `IN_IGNORED`
  after `IN_DELETE_SELF`/`IN_MOVE_SELF`, so the watch must be added again on the path.

## Decision
- **Focus-in rechecks open files.** When the window becomes active, `Editors::recheck_on_focus`
  hands each open file's path and stamp to a background task, which runs `disk_state`
  (one `stat` each, a read only when length or time differ, or the time is whole-second:
  ADR 1072). The results come back to the UI thread, which applies them the way a watcher
  event would: clean tabs reload, dirty tabs get the conflict bar. Iridis's own last write
  counts as unchanged (ADR 1073).
- **Watches are re-armed after a replace.** When a watcher batch touches a kept path
  outside the tree, ide-fs adds the watch on that path again, which picks up the new inode.
  This runs in the non-recursive mode Linux uses for these files.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Recheck on focus off the UI thread; re-arm on replace** | n `stat`s per focus-in on a worker | two small hooks | changes appear when the user comes back, as in IntelliJ | — |
| B. Poll open files every few seconds | constant wakeups, against the idle-power budget | simple | — | battery drain |
| C. Watch the parent folder of every file outside the tree | one watch per folder | more events to filter | — | watch limits on Linux |
| D. Recheck on the UI thread | a slow mount blocks the window on every focus | simplest | — | the stall the perf rules forbid |

## Tests
`crates/ide-fs/tests/watch.rs` `a_kept_file_outside_the_tree_survives_atomic_replaces`:
three atomic replaces in a row, each reported (main: the second wasn't). Five runs in a row
passed. The focus recheck reuses `disk_state`, tested in `ide-doc`.
