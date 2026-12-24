# 1185 — An `index.lock` that a git Iridis cannot see may hold is never removed by Iridis

**Status:** accepted; amended by ADR 1202 (Iridis in WSL, VirtualBox shared folders)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 6) · **Related:** ADRs 1124, 1090

## Context
**Git: Remove Stale Index Lock** removes `.git/index.lock` only when a scan of the process table
finds no `git` and the lock is at least 5 s old (ADR 1124). The scan sees only the processes of
this machine, and only those of the sandbox Iridis runs in. A git it cannot see may be holding
the lock:

- on a network or FUSE drive (NFS, SMB, sshfs), a git on another machine;
- Iridis on Windows with the repository in WSL (`\\wsl.localhost\…`), a git inside WSL;
- Docker Desktop on macOS and Windows runs dev containers in a VM, so a git in the container;
- Iridis in a Flatpak sandbox or a container, a git outside it.

Removing a live lock lets two gits write the index at once, which can corrupt it. Age says
nothing: `git commit` holds `index.lock` for as long as its message editor is open, which can
be hours.

## Research
- **git** never removes another process's `index.lock`; its message tells the user to make sure
  no git is running and remove the file by hand.
- **IntelliJ** (IJPL issues in JB-18) offers to remove `index.lock` after asking; reports of
  corrupted indexes on network drives followed.
- **Network file systems:** Linux reports them in `statfs`'s `f_type` (NFS 0x6969; SMB 0x517B,
  0xFF534D42, 0xFE534D42; FUSE 0x65735546; 9P 0x01021997, used for WSL's Windows drives and VM
  shares; Ceph, AFS, Coda, OCFS2, GFS2, Lustre). macOS reports them in `f_fstypename` (`nfs`,
  `smbfs`, `afpfs`, `webdav`, macFUSE). Windows has UNC paths and `GetDriveTypeW` returning
  `DRIVE_REMOTE` for mapped drives.
- **Sandboxes:** Flatpak puts `/.flatpak-info` in every sandbox. Docker creates `/.dockerenv`,
  and Podman creates `/run/.containerenv`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Refuse on such paths: the lock is kept, and the message says why and names the file to delete by hand** | One `statfs` and a few file tests, only after a failed write | `ide_fs::unseen`, reusable for other "is anything else running" checks | The user is told exactly what to do | A user who knows no git runs must use a terminal or file manager |
| B. A longer minimum age (an hour) there | Free | Small | One command still works | A commit editor open for an hour on another machine loses its commit and may corrupt the index |
| C. A stronger warning and a confirmation | One dialog | A dialog in the hardening window (ADR 0711) | — | Confirmations are clicked through; the risk is unchanged |

## Decision
**A.**
- `ide_fs::unseen::unseen_processes(path)` gives a reason when a process Iridis cannot see may
  use the path: Iridis in a Flatpak or container; the path on a network, FUSE or 9P file system
  (Linux), a network file system (macOS), a UNC path, WSL or a network drive (Windows); or a
  project with a dev container on macOS or Windows.
- `IndexLock::unseen` holds it. Such a lock is never `removable()`, whatever its age or the
  process table says. Its message reads "Iridis cannot tell whether a git is using it: {why}.
  It will not remove the lock. If you are sure no git is running there, delete the file
  yourself, then try again." The message names the file, as before.
- Iridis on a local disk is unchanged.

## Consequences
- The Linux run container is a container, so there the crash case `mid-commit` now expects
  the lock kept, with that message, and deletes it itself before committing. On main it
  removed the lock ("removed the lock from inside a container, where a git outside it cannot
  be seen"). The founder's Mac run still covers the removal itself.
- Tests: `ide-git` `lock::removal_tests::a_lock_a_git_could_hold_unseen_is_kept` (an injected
  NFS reason, and this machine's own check in a container); `ide-fs`
  `unseen::tests::local_folders_are_seen`, `shared_file_systems_are_known`.
- Founder checks: a repository on an SMB share (macOS) and in `\\wsl.localhost\` (Windows)
  keeps a planted stale lock and says why (`docs/demo/README-macos.md`, `README-windows.md`).
