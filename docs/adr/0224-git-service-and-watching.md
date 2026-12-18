# 0224 — Git service: one thread per repository; ide-fs watcher on the git directory, events classified into scoped refreshes; worktree changes forwarded from the project watcher

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-09 (core), under spec §13.0 · **Tickets:** C-09 · **Related:** ADRs 0142–0143 (ide-fs watching), 0220, 0222

## Context
External `git` commands run in the terminal (VC-01) must show up without a manual
refresh: watch `HEAD`, the index, refs and `packed-refs`, debounce, and don't re-read
everything. C-09 asks to reuse ide-fs's watchers. The GUI already runs an ide-fs
`FsWatcher` on the project root for the tree. That watcher sees worktree edits, but the
`.git` directory is outside what it reports usefully: the tree drops `.git`, and on
Linux the per-directory backend watches only the tree's directories.

## Research
**Event sources:**
- **Git directory.** The service starts its own ide-fs `FsWatcher`, with the same
  debounce as everything else (50 ms quiet, 300 ms at most; ADR 0143). Watch sets:
  - **Linux** (inotify, per directory, ADR 0142): the git dir, the common dir (for
    linked worktrees), `refs/`, and every directory under `refs/heads` and
    `refs/remotes`, at most 4,096. Directories created later (a new branch namespace)
    are added after each batch (`Watch::sync`).
  - **macOS and Windows** (one recursive watch): the common dir. A `Filter` drops
    `objects/`, `logs/`, `hooks/`, `lfs/`, `rr-cache/` and `modules/`, so a
    `git gc` or fetch storm is not even delivered.
- **Worktree.** The GUI forwards the project watcher's `FsBatch`es
  (`GitService::worktree_changed`); there is no second worktree watcher. `paths_changed`
  and `worktree_rescan` serve callers without a batch.
- **Explicit.** `GitService::refresh()`.

**Classification** (`classify_git_path`, public and unit-tested). It maps a path to
`None | Index | Head | Refs | All`:

| Path | Class |
|---|---|
| `index` | `Index` |
| `HEAD`, `ORIG_HEAD`, `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `rebase-merge/`, `rebase-apply/`, `refs/heads/*`, `packed-refs`, `worktrees/<n>/HEAD` | `Head` |
| `refs/remotes/*`, `FETCH_HEAD` | `Refs` |
| `config`, `info/exclude`, overflow or rescan | `All` |
| `*.lock`, `objects/`, `logs/`, `hooks/` | `None` |

Worktree rules files are handled separately: `.gitignore` and `.gitmodules` widen the
refresh to the whole worktree, and `.gitattributes` widens it to everything.

**Coalescing.** The thread drains every queued message before refreshing. It merges them
into one `Refresh` (ADR 0222) and publishes one `GitUpdate::Status(Arc<Status>)` through
the sink. A `git commit` (index, `HEAD`, a ref, logs and objects, about a dozen events)
becomes one refresh.

**Measured** (`tests/service.rs`, debug build, Linux). An external `git add` showed up
about 51 ms after the command, which is roughly the 50 ms debounce. Also covered:
`commit`, `checkout -b`, `stash`, `reset`, `fetch`, fast-forward merge, another tool's
`git status` (published with `bases_changed == false`), and a linked worktree.

**Failure modes:**
- If the watcher cannot start (the inotify limit), the service publishes
  `WatchUnavailable(reason)` and keeps working on worktree batches and `refresh()`.
- A failed refresh (a repository mid-operation) publishes `Error` and keeps the previous
  snapshot.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Own git-dir watcher via ide-fs + project watcher's batches for the worktree** | Watches only what matters; one refresh per burst | Reuses ide-fs's debounce, storm handling and per-OS backends | External commands visible within about 50 ms | One extra watcher per repository |
| B. Poll `HEAD`, index and refs mtimes every N seconds | Constant small cost | Simple | Up to N s stale | — |
| C. Widen the project watcher to `.git` | One watcher | Couples the tree's filter to git | — | `.git/objects` storms in the tree's queue |
| D. Only refresh on window focus | Zero background cost | — | Stale while visible (split screen with a terminal) | — |

## Decision
Option A: `GitService::start(repo, ServiceConfig, sink)` owns one thread, one
`StatusEngine` and one git-dir watcher. The sink runs on the service thread; the GUI
posts to its own event loop from there. Dropping the service stops the thread and the
watcher.

## Reasoning
1. **Performance.** Events in `objects/` (the bulk of any git command) are never
   classified on macOS and Windows and cost nothing on Linux. Refreshes are scoped.
2. **Developer experience.** Same watcher type and debounce as the rest of the IDE. The
   classification is a pure function with tests.
3. **UI polish.** Terminal commands are reflected about 50 ms later, with one update per
   command.

## Consequences
- Proposed ide-fs additions (not required now): `FsWatcher::unwatch`, so ref
  directories deleted by `git pack-refs` stop being watched; today the watch just goes
  away with the directory. Also a documented guarantee that `watch_file` accepts
  directories on Linux.
- Submodule git dirs (`.git/modules/<m>`) are not watched. A submodule's `HEAD` change
  shows up through the superproject's worktree batch (the submodule's `.git` file
  directory changes), or on refresh.

## How to overrule
Pass a `WatchConfig` with a longer debounce, or drive `StatusEngine` directly with the
GUI's own triggers.
