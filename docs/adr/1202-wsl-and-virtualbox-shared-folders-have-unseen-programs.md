# 1202 — Iridis in WSL, and VirtualBox shared folders, are places where a git Iridis cannot see may run

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch S, under spec §13.0 · **Tickets:** hardening S (finding 5; review of batch Q) · **Amends:** ADR 1185

## Context
ADR 1185 keeps a stale `index.lock` when a git Iridis cannot see may hold it
(`ide_fs::unseen::unseen_processes`). The review of batch Q found three places it missed:

- **Iridis inside WSL 2 with the repository on WSL's ext4.** Windows programs reach it through
  `\\wsl$\…` (`git.exe` in a Windows editor or GitHub Desktop, a Windows-side AI agent). They
  are not on WSL's process table, and ext4 looks local.
- **Iridis inside WSL 1** (repository on a Windows drive, `drvfs`): the same, with Windows
  programs working on the drive directly.
- **VirtualBox shared folders** (`vboxsf`, `statfs` magic `0x786F4256`): the host's
  programs use them.

## Research
- WSL sets `WSL_DISTRO_NAME` in every WSL shell, and registers its Windows-interop
  handler as `/proc/sys/fs/binfmt_misc/WSLInterop` (`WSLInterop-late` on newer WSL builds
  with systemd). Both can be missing: `sudo` and systemd units drop the variable, and
  interop can be turned off in `wsl.conf`. The kernel's release string is
  `…-Microsoft` in WSL 1 and `…-microsoft-standard-WSL2` in WSL 2
  (`/proc/sys/kernel/osrelease`), unless a custom kernel is built.
- WSL 2's Windows drives are 9P (already listed); newer builds may use virtiofs, which reports
  FUSE's magic (already listed). WSL 1's `drvfs` needs no magic once Iridis knows it is in WSL.
- `vboxsf` reports `0x786F4256` ("VBox").

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Treat Iridis in WSL (variable, interop handler or kernel string) like a sandbox: every path may be used by programs Iridis cannot see; add `vboxsf` to the shared file systems** | Two file tests and one 256-byte `/proc` read, only on the rare action | The detection reads its inputs through a small `Probe` trait, so unit tests feed them | The message says why: "Iridis runs in WSL, where programs on Windows can use the repository…" | A WSL user who never uses Windows tools must remove a stale lock by hand |
| B. In WSL, only paths under `/mnt/` | Same | Same | — | Misses `\\wsl$` access to ext4, the case the review found |
| C. Look for Windows `git.exe` processes through interop (`tasklist.exe`) | A Windows process start, seconds | Works only with interop on | — | Slow, and still racy |

## Decision
**A.** `sandbox_from(&dyn Probe)` (Linux) adds the WSL check after the Flatpak and container
checks. `SHARED_FS` gains `vboxsf`; `shared_kind(f_type)` is the lookup, low 32 bits as before.

## Tests
`ide-fs` `unseen::tests::wsl_is_a_place_with_unseen_programs` (the variable, both interop
handlers, the WSL 1 and WSL 2 kernel strings, an empty variable and a plain kernel) and
`unseen::tests::virtualbox_shared_folders_are_shared`. Both failed on main: no WSL input was
detected ("WSL_DISTRO_NAME: not detected"), and `0x786F4256` was not a shared file system.
Founder check on Windows with WSL: `docs/demo/README-windows.md`.

## How to overrule
Remove the `wsl` call from `sandbox_from` and the `vboxsf` row.
