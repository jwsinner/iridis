# 1075 — Recovery snapshots in one locked folder per running Iridis

**Status:** accepted; amended by ADRs 1181 (a held snapshot is never replaced) and 1183 (a folder being claimed is never taken)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (VSC-05, JB-03) · **Related:** ADRs 0123, 0124, 1070

## Context
Unsaved text is snapshotted about once a second to `<data>/recovery/` (ADR 0123). At every
start, `triage()` moves each snapshot that differs from disk into `held/` and offers it
("Restore", "Later", "Discard"). Snapshots carry no owner. So a second Iridis (`iridis .` in
another terminal, likely for a Neovim user) took the *first* one's live snapshots and
offered them. "Restore, then save" in the second window put stale text on disk. Meanwhile
the first window's later save deleted only its own copy, and the held one came back at the
next start.

## Research
- **IntelliJ** puts a lock file in its system folder and refuses a second process on the
  same configuration, or hands it to the first (IJPL-160882, IJPL-8459).
- **VS Code** keeps hot-exit backups per window (a folder per workspace hash) and lets one
  process own them, with an instance lock for the main process.
- **Vim** swap files record the pid. Vim checks whether it's alive and asks ("Swap file
  already exists") rather than taking it.
- **Locks the OS drops on death:** `flock` on Unix and `LockFileEx` on Windows, both
  behind Rust's `File::try_lock` (stable since 1.89), are released when the process exits,
  whatever way it exits, `SIGKILL` included. A pid alone can be reused.

## Decision
- **One folder per process**: `<data>/recovery/run-<pid>-<n>/`, created on first use
  (`recovery::instance_dir`), with `owner.lock` held under `try_lock` for the process's whole
  life. Snapshots of this process go there.
- **Triage takes only folders whose owner is gone**: the lock can be taken. A folder whose
  lock is held belongs to a running Iridis; it's logged and left alone. The root folder
  itself, which older builds wrote to, is triaged as before. Dead folders are emptied into
  `held/` (stale `.snap.tmp` files removed) and deleted when nothing is left in them.
- **A clean exit** removes the process's own folder if it's empty.
- **`held/`** stays shared: it holds text whose owners are gone. Two windows started at the
  same moment after a crash could both offer the same held snapshot. This is a known
  limitation, and restoring is undoable.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A locked folder per process** | one `create_dir` and lock at the first snapshot; triage tries one lock per folder | locks the OS releases on death; no pid checks | a second window offers nothing it doesn't own | old folders of crashed runs are cleaned at the next start |
| B. Owner pid in each snapshot header, alive-check at triage | the same | pid reuse makes "alive" unreliable; a format change in `ide-doc` | — | a reused pid hides a dead run's text indefinitely |
| C. Single-instance Iridis (second launch opens a window in the first) | — | a new IPC feature; the hardening window takes no features (ADR 0711) | — | — |
| D. Lock the whole recovery folder | the same | simple | a second window has no recovery at all | its unsaved text is lost in a crash |

## Tests
`crates/ide-ui/src/recovery.rs` `a_running_instance_keeps_its_snapshots`:
- a claimed folder with a snapshot is not offered, and stays in place;
- once the lock is released, the snapshot is offered.

The crash cases `mid-edit` and `mid-save` (`cargo xtask crash`) restart after `SIGKILL` and
see the dead run's text offered.
