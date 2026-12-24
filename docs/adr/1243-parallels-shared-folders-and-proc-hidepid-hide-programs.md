# 1243 — Parallels shared folders and a `/proc` mounted with `hidepid` count as places where a git may be unseen

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch W, under spec §13.0 · **Tickets:** hardening W (finding 5; review of batch S) · **Amends:** ADRs 1185, 1202

## Context
The stale `index.lock` check (ADR 1124) offers to remove the lock when no `git` is on the
process table, unless `ide_fs::unseen::unseen_processes` says a git Iridis cannot see may be
using the repository (ADRs 1185, 1202). A false "nothing unseen" risks deleting the lock of a
git that is running. Two gaps:

1. **Parallels shared folders.** Parallels Tools' old kernel module `prl_fs` (magic
   `0x7C7C6673`) is not in `SHARED_FS`. coreutils' `stat` lists it as remote
   (`case S_MAGIC_PRL_FS: /* 0x7C7C6673 remote */`, `src/stat.c`; coreutils 9.4's `stat` here
   knows the name). Newer Parallels Tools serve shares through FUSE, already listed.
2. **`/proc` with `hidepid`.** Mounted with `hidepid=1`/`noaccess` (other users' process
   folders unreadable), `hidepid=2`/`invisible` (hidden) or `hidepid=ptraceable` (only those this
   process may trace), the scan does not see another user's git, such as a `sudo git` in a
   terminal. Hardened distributions and some multi-user hosts mount `/proc` this way. Root sees
   every process, and so does a member of the group the mount's `gid=` names (`proc(5)`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Add `prl_fs` to `SHARED_FS`; read `/proc/mounts` in `sandbox_from` and report `hidepid` other than `0`/`off`, unless the effective uid is 0 or the process is in the mount's `gid`** | Two small reads of `/proc`, only for the rare lock check | Same `Probe` seam, unit-tested over the inputs | The message says why removing is not offered | An unusual mount (`/proc` mounted twice) is read from the last line for `/proc`, the one in effect |
| B. Compare the scan's process count with `/proc/loadavg`'s total | — | — | — | Racy, and threads and processes mix |
| C. Treat a `hidepid` mount as fine | — | — | — | A `sudo git`'s lock could be removed while it runs |

## Decision
**A.** `SHARED_FS` gains `(0x7C7C_6673, "Parallels shared folder")`. `sandbox_from` gains
`proc_hides_others`: the last `proc` mount on `/proc` in `/proc/mounts`; its `hidepid=` value
other than `0` or `off`; then `/proc/self/status`: effective uid `0`, or the mount's `gid=` among
the `Gid:` and `Groups:` values, means all is seen. Unreadable files mean nothing is known to
be hidden (as before). `Probe` gains `text` (a whole small file, at most 64 KiB).

## Tests
`ide-fs` `unseen::tests::parallels_shared_folders_are_shared` (on main: panicked, `prl_fs`
not found) and `unseen::tests::proc_hiding_other_users_processes_is_a_place_with_unseen_programs`
(on main: panicked, `rw,nosuid,nodev,noexec,relatime,hidepid=2: not detected`). The second also
checks `hidepid=0`, `off`, `subset=pid` and no option as nothing hidden, root and a `gid=` member as
seeing all, and no readable mounts as before.

## How to overrule
Remove the `SHARED_FS` entry and the `proc_hides_others` call.
