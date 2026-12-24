# 1124 — A stale `index.lock` is named, and removable only when no git is running

**Status:** accepted; amended by ADR 1185 (never removed where a git Iridis cannot see may hold it)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (JB-18) · **Related:** ADRs 0223, 0814

## Context
A git killed mid-write (a crash, a power cut, an IDE killed during a commit) leaves
`.git/index.lock`. Every later write fails with "fatal: Unable to create '…/index.lock':
File exists." On main, Iridis showed that line as a generic failure (`ErrorKind::Other`),
with no way out short of a terminal (IJPL issues in JB-18). Removing the lock while a git
*is* running loses that git's change, so a blind "delete the lock" button is wrong too.

## Decision
- A write that fails while `index.lock` exists is `ErrorKind::IndexLocked`. Its message
  names the file, says whether a git process is running (one scan of the process table,
  `ide_proc::process_names`: `/proc` on Linux, `libproc` on macOS, a Toolhelp snapshot on
  Windows; only after a failed write), and adds git's own words.
- **Git: Remove Stale Index Lock** (palette) removes the lock only when no `git`, `git.exe`
  or `git-*` process runs and the lock is at least 5 s old. It looks twice and checks the
  lock is unchanged (same mtime and size) between the looks. Otherwise it keeps the lock
  and says why. If the process table cannot be read, the lock is kept.
- Iridis never removes the lock by itself.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Name it; remove on request when no git runs** | One process scan, only after a failed write | One command fixes the common case | A clear message instead of git's line | A git started between the second look and the removal (a few µs) |
| B. Remove automatically when stale | Same | No step | — | Takes a lock from a slow git on a network drive |
| C. Only explain (no command) | — | The user needs a terminal | — | — |
| D. Lock age alone | Free | — | — | A long rebase holds the lock for minutes: age says nothing |

## Tests
`crates/ide-git/tests/writes.rs::a_stale_index_lock_is_reported_and_removable` (failed on
main: left `Other`, right `IndexLocked`). `lock::tests` for the rules, including a git seen
on the second look. The crash case `mid-commit` (`cargo xtask crash`) plants a stale lock,
expects the locked outcome, runs the command, then commits.
