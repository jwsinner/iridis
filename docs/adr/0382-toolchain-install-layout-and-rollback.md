# 0382 — Installs go to `~/.elixir-install` (per user), staged in its `tmp/` and committed by rename, with markers, one lock, and rollback of everything a failed run created

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14

## Context
The acceptance criteria: a cancelled or failed install leaves nothing half-installed on
`PATH`; installs are per user (no administrator rights); progress, cancel, rollback. The
official installer extracts straight into the final directory, so an interrupted run leaves
a partial tree that looks installed.

## Research
- Same-directory `rename(2)` (and `MoveFileExW` on Windows, which `std::fs::rename` uses)
  is atomic for a directory when the target does not exist; staging must be on the same
  file system as the destination, so `<root>/tmp` (the official installer's own download
  directory) is the right place.
- OTP's Linux `Install` script writes the root path into `bin/erl`, `bin/start` and the
  boot scripts. Its `-cross` flag writes the given final path while operating on the
  current directory (used by cross-compilation), so the tree can be configured in staging
  and then moved. Checked: `bin/erl` contains `ROOTDIR="<final>"` after the move.
- Two IDE windows can both offer Install. `std::fs::File::try_lock` (Rust 1.89) is an OS
  advisory lock (flock / LockFileEx) released when the process dies.
- The official installer reuses a present `installs/otp/<v>` directory (it skips the
  download when the directory exists).

## Alternatives
- **A. Stage in `<root>/tmp`, configure there, rename into place, check, then mark
  complete; roll back on any failure** (chosen).
- **B. Extract in place, delete on failure** (the official script's way, plus cleanup). A
  crash mid-extract leaves a tree that looks installed.
- **C. Install under Iridis's data directory.** See ADR 0380 alternative C.

## Decision
- **Root**: `IRIDIS_TOOLCHAIN_ROOT` if set (tests, perf), else `~/.elixir-install`
  (`%USERPROFILE%\.elixir-install` on Windows). Final directories exactly as the official
  installer: `installs/otp/<v>`, `installs/elixir/<v>-otp-<M>`.
- **Steps** (`install::Installer::run`): lock `tmp/.iridis-install.lock` with `try_lock`,
  retried for 250 ms (a process being spawned at the moment the previous holder unlocked
  shares the lock until its `exec`; found by the parallel tests), then busy → "Another
  Iridis window is installing"; remove leftovers of earlier interrupted
  Iridis runs (`tmp/*.part`, `tmp/*.staging`, and install directories whose Iridis marker
  says `staged`; never a directory without an Iridis marker); per archive not present:
  expected digest (ADR 0381) → download into `tmp/<file>.<pid>.part`, hashing → extract into
  `tmp/<tool>-<name>.<pid>.staging` (paths checked: no absolute paths, no `..`, symlinks
  must stay inside, hard links copied) → Linux OTP: `/bin/sh Install -cross -sasl <final>`
  in staging, `LC_ALL=C` → marker `.iridis-install.json` with state `staged` → rename into
  place (an error if the destination appeared meanwhile) → check (`erl` starts `crypto`;
  `elixir -e 'IO.puts System.version()'`), with the new bin directories first on `PATH` →
  Hex and Rebar (ADR 0387) → markers `complete`.
- **Marker** (JSON): format, tool, version, URL, sha256, how verified, installed-at,
  state. Directories installed by the official installer have none and are reused as they
  are, never modified or removed.
- **Rollback**: every file and directory the run created is recorded; any error, cancel or
  failed check before the markers say `complete` removes them, committed directories
  included. Cancel is a shared flag checked between download chunks, archive entries and
  while waiting on the configure and check processes (which are stopped through the
  supervisor).
- **Nothing is put on any `PATH` by installing.** Resolution finds the install afterwards
  (ADR 0385); shell profiles change only on their own opt-in (ADR 0386).
- Processes (Install, erl, elixir, mix) are spawned through the IDE's `Supervisor` (ADR
  0011), with the install's `HostEnv`, in the staging or temp directory, never in a
  project.

## Reasoning
A directory under `installs/` is either absent, complete, or marked `staged` (cleaned up
by the next run). Rename-commit makes the visible state change one atomic step per
directory, which is what "nothing half-installed" requires.

## Consequences
- Tests (`install/tests.rs`, fake downloader and fake OTP tree): step sequence, final
  `ROOTDIR`, permissions, markers, checksum mismatch, cancel during download, failed check
  after commit, reuse of an official install, missing checksum, busy lock, leftovers. All
  leave `installs/` as they found it on failure.
- A crash between rename and `complete` leaves a `staged` directory that resolution skips
  (the discover step reports it as incomplete) and the next install removes.
- Uninstall is not offered yet; the doctor lists each install with its directory.

## How to overrule
To install elsewhere, set `IRIDIS_TOOLCHAIN_ROOT` or change `Layout::from_env`. To skip the
check, construct the installer with `check: false`.
