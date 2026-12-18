# 0350 — Folders open from the saved tree: `open_with(…, Persist)` with re-stat, caches under `IRIDIS_DATA_DIR` when it is set, the tree saved on quit

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-06, under spec §13.0 · **Tickets:** P-06

## Context
P-03 made `ide_fs::FsWorkspace::open_with(…, Some(Persist))` start from the tree the last
session saved, validated by re-stat (ADR 0301), and save it when the workspace is dropped.
The GUI still called `FsWorkspace::open`, so every open walked the whole project. On Linux
it then listed every directory a second time after adding its inotify watch.

Three things decide whether the cache is useful in the app:
- where the saved trees live;
- when they are saved;
- what the startup path pays for them.

The perf harness isolates a profile with `IRIDIS_DATA_DIR` (ADR 0112): a cold run gets a
fresh data directory. ide-fs's default tree directory is the user cache directory, which
that variable does not move. A "cold" perf run would then find the previous run's tree, and
the user's real cache would collect perf runs' trees.

GPUI's `App::quit` runs the `on_app_quit` handlers (up to 200 ms for their futures,
`SHUTDOWN_TIMEOUT`) and exits. It does not drop the window's entities, so the workspace's
`FsWorkspace` was never dropped on quit and would never save.

## Decision
- `fsws::open` (used by the startup prefetch thread and by later folder opens) calls
  `FsWorkspace::open_with(root, WalkOptions::default(), WatchConfig::default(),
  Some(Persist { cache: TreeCache::new(tree_cache_dir()), source: Box::new(Restat) }), …)`.
  The first `Tree` event is the validated saved tree, or a walk when there is none or it is
  rejected. The UI code is unchanged: it receives a tree either way.
- `tree_cache_dir()` is `<IRIDIS_DATA_DIR>/cache/tree` when the override is set, else
  `TreeCache::default_dir()`. This is the rule the git stat cache already follows
  (`workspace_git.rs`). The dependency cache follows it too (`<data>/cache/index`,
  ADR 0351).
- The tree is saved:
  - when the folder's workspace is dropped: a folder switch drops it on the background
    executor, and closing the window drops it with the window;
  - on quit: an `on_app_quit` handler of the workspace takes the `FsWorkspace` and drops
    it, which joins the ide-fs thread and saves. This is synchronous, about a millisecond
    for phoenix-with-deps (a 65 KB file).
- The outcome is logged: `first tree: Some(Warm { checked: 201, dirty: 0 }) in 3.9 ms`.

Nothing is added before `ttw.s1`. The load and re-stat run on the ide-fs thread, which the
prefetch thread starts in `main` before GPUI. A warm open costs less than the walk it
replaces (ADR 0301: 0.31 ms against 1.63 ms on phoenix-with-deps).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. `open_with` + `Restat`, validated before the first tree; cache dirs under `IRIDIS_DATA_DIR` when set; save on drop and on quit** | Warm open ≈ 0.2× a walk, on the ide-fs thread; no second listing on Linux | One code path for cold and warm; perf cold runs stay cold | Correct tree in the first frame |
| B. Publish the saved tree at once, then fix it up | First tree ~0.2 ms sooner | Two answers per open | Flicker when something changed (ADR 0301 rejected it) |
| C. Always the crate default directory | Same | Perf "cold" runs read earlier runs' trees; perf runs fill the user's cache | — |
| D. Also save periodically (crash resilience) | A save every N seconds on the ide-fs thread | More writes for a rare case; a crash only costs one cold walk | — |

A. D can come later if crash recovery data shows reopen-after-crash matters.

## Consequences
- Perf scenarios with `state = "warm"` now measure a saved-tree open. Their warm-up runs
  save the tree (ADR 0353 makes those stamps non-racy).
- A process killed without quitting (SIGKILL, crash) keeps the previous saved tree. That
  tree is validated next time, so the result is still correct.
- No new dependency. No change to ide-fs.

## How to overrule
Pass `None` instead of the `Persist` in `fsws::open`, and drop the quit handler.
