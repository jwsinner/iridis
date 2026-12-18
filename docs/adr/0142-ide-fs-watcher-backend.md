# 0142 — File watching: notify 9, one inotify watch per walked directory on Linux, one recursive watch elsewhere

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent reviews) · **Tickets:** B-06, C-05 (build output), C-09 (git)

## Context
B-06: OS file watchers (create/modify/delete/rename where the OS allows), mapped to the
walk structure and to open documents; a 10k-file `git checkout` must not stall the UI.
ADR 0021 allows CC0-1.0 (`notify`'s license).

## Research
- `notify` 9.0.0 is already in the graph (gpui-component), same version and features:
  no new crate. Backends: inotify (Linux), FSEvents (macOS, recursive natively, one
  stream), ReadDirectoryChangesW (Windows, recursive natively, one handle, 64 KiB buffer).
  It reports `Flag::Rescan` for inotify `IN_Q_OVERFLOW`, FSEvents `MustScanSubDirs` and
  Windows `ERROR_NOTIFY_ENUM_DIR` (buffer overflow). On inotify it emits rename `From`,
  `To` and a paired `Both` (cookie-matched); on Windows `From` then `To`; FSEvents reports
  unpaired renames.
- notify's recursive inotify mode walks the tree itself and adds a watch for every
  directory, including `_build/` (one per dependency + `ebin`), `deps/`, `.git/objects/??`
  (256) and `node_modules`. `update_paths` adds many non-recursive watches in one
  round trip to its event thread.
- `fs.inotify.max_user_watches` is 8,192 on older kernels (Linux < 5.11 default),
  RAM-scaled up to ~1M on newer ones (243,468 on the reference machine).
- `notify-debouncer-full` (MIT/Apache) pairs renames using file IDs and keeps an
  unbounded per-path event map; it would sit between us and the storm limits.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. notify 9 raw events; Linux: non-recursive watches on exactly the walked directories (synced from the tree); macOS/Windows: one recursive root watch + prefix filter for unloaded subtrees; own debounce (ADR 0143)** | No watches (and no events) for `_build`, `deps`, `.git` on Linux; one OS handle elsewhere | Already a dependency; one place decides what is watched (the tree) | Changes in visible folders always arrive | New directories need a watch added after their walk: re-listed once to close the gap |
| B. notify recursive on the root everywhere | Linux: thousands of extra watches and events during `mix compile`/`git` operations | Simplest | Same | Watch limit exhausted on big projects with deps |
| C. notify-debouncer-full | As B, plus unbounded per-path state | Rename stitching for free | Same | Storm memory not bounded; less control over coalescing |
| D. Polling | CPU proportional to tree size forever | Portable | Latency of the poll interval | Battery |
| E. Own inotify/FSEvents/RDCW bindings | Marginal | Three unsafe backends to own | — | Reimplements notify |

## Decision
Option A. `FsWatcher::sync_dirs(&tree)` diffs the watched set against
`tree.loaded_dirs()` (Linux) and returns newly watched directories, which the service
re-lists once (files created between a directory's walk and its watch). On macOS and
Windows the root is watched recursively before the walk starts, and events under
unloaded or skipped directories are dropped by a sorted-prefix filter before they count
towards storm limits. Open documents outside walked directories get a file watch (Linux)
or a filter exemption (elsewhere). A watch-limit error becomes a `Warning` event for a
notice ("raise fs.inotify.max_user_watches"), never a failure.

## Reasoning
1. **Performance.** On Linux the watcher costs nothing for build output and dependencies,
  which is where most file system churn happens during development.
2. **Developer experience.** No new dependency; the watched set is derived from the tree,
  so there is no second notion of "what is in the project".
3. **UI polish.** Renames are reported as renames where the OS pairs them (Linux, Windows),
  so open tabs can follow a moved file.

## Consequences
- `_build/` and `deps/` changes are not observed on Linux unless loaded; C-05 (build
  coordination) learns about compiles from the job runner, not from the watcher. A
  dependency's directory added or removed under a *loaded* `deps/` is seen.
- `.git` is never watched through the tree; C-09 adds explicit watches on `.git/HEAD` and
  `.git/index` if it needs them.
- WSL2 on `/mnt/c` gets no inotify events (notify docs); a polling fallback is a follow-up
  if users hit it.

## How to overrule
Option B is a one-line change in `FsWatcher::new` (`RecursiveMode::Recursive` and no
`sync_dirs`).
