# 1150 — A watch limit is a lasting state with a rescan on focus; a remounted root is watched again; the open-file limit is raised; a home folder opens lazily

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (VSC-12, ZED-23, VSC-16) · **Related:** ADRs 0301, 0323, 0711

## Context
- **VSC-12.** Linux gives each user 8,192 inotify watches by default on older kernels and 128
  inotify instances. Past either, `ide-fs` logged a warning once and the folders it could not
  watch never reported a change again. Nothing in the UI said so.
- **VSC-16.** A project folder that is deleted and made again (a `git clone` into the same
  name, a remounted network share, a restored backup) has a new inode. The old watches point
  at nothing: on main no change in the new folder was ever seen.
- **ZED-23.** macOS's default soft open-file limit is 256; watchers, Expert, terminals and git
  share it. Opening `~` walked `Library`, `Downloads` and caches before anything showed.

## Decision
- `ide_fs::watch::WatchLimit` (`Watches`, `Instances`, `OpenFiles`) names a limit error
  (ENOSPC, EMFILE). The workspace service publishes `WorkspaceEvent::Watching(Some(limit))`
  once, keeps going with what it could watch, and publishes `Watching(None)` when a later
  full install succeeds.
- The status bar shows **File watching limited** while it lasts. Its tooltip says changes in
  some folders show when the window regains focus. A click copies the `sysctl` command that
  raises the limit, says to add it to `/etc/sysctl.d` to keep it, and rescans. Iridis never
  changes system settings itself.
- `FsWorkspace::rescan()` runs when the window gains focus. It costs one `stat` of the root
  when nothing is limited. If the root's device and inode changed, the watcher is recreated,
  the root is walked again and a `rescan` batch is sent. While watching is limited, it re-stats
  the folders that were dirty and installs the watches again.
- `ide_proc::raise_open_file_limit` raises the soft `RLIMIT_NOFILE` to 10,240, macOS's
  `OPEN_MAX`, at startup, never above the hard limit and never lower than it was.
- When the project root is the home folder or contains it, the big private folders
  (`Library`, `Downloads`, `.cache`, `.cargo`, `AppData` …) start unloaded, as `deps` does.
  They load when opened in the tree.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A lasting state, a rescan on focus, the user raises the limit** | One `stat` per focus when all is well | The user learns why changes were missed and how to fix it | One status item; nothing modal | Changes in unwatched folders arrive only on focus |
| B. Poll unwatched folders on a timer | Wakeups all the time, against ZED-22 | Silent | — | Battery; disk spin-up |
| C. Fall back to `fanotify` or polling for the whole tree | Needs root (fanotify) or polls | — | — | Root; cost |
| D. Raise the sysctl from the app | — | — | — | Changes the system without asking (forbidden) |

## Consequences
- **Tests:** `ide-fs/tests/edges.rs`: `past_the_watch_limit_the_state_lasts_and_a_rescan_catches_up`
  (a `watch_cap` test hook stands in for the kernel limit),
  `a_root_that_comes_back_as_a_new_folder_is_watched_again`, `a_rescan_with_nothing_missed_is_quiet`,
  `limit_errors_are_recognised`; `ide-proc/tests/nofile.rs::a_low_open_file_limit_is_raised_but_never_lowered`;
  `fsws::tests::a_home_folder_starts_with_its_big_and_private_folders_unloaded`.
- **On main:** the remount test failed with "a file created in the returned root was not
  seen". The limit, rescan and open-file APIs are new, so their tests cannot run on main.
- **Founder, Mac:** opening `~` shows no privacy prompt for Desktop, Documents or Downloads
  until one of them is opened in the tree.
