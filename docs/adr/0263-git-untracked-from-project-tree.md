# 0263 — Untracked files from ide-fs's project tree; gix walks only what the tree did not load

**Status:** accepted (lead agent reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-02, under spec §13.0 · **Tickets:** P-02

## Context
ide-git's first status on the 100k-file synthetic repository took 63–67 ms, while
`git --no-optional-locks status --porcelain=v2` took 51.5 ms (docs/perf/c-09-git.md).
About 40 ms of that is gix's `dirwalk` reading every directory to find untracked files.
ide-fs's file tree has already read those same directories, and has applied the same
ignore rules: ide-fs uses gix-ignore with git's sources (ADR 0140).

Walking the worktree a second time is redundant work, like re-diffing a whole tree instead
of tracking what changed.

Tracked files need only a stat comparison against the index. gix's `index_worktree` already
does this in parallel; it is the fsmonitor-like part. Watcher-reported paths already take
the scoped path (ADR 0222, ≤ 256 paths).

## Decision
`StatusEngine::refresh_with_tree(&Refresh, &ProjectTree)` and
`GitService::start_with_tree` / `tree_changed(Arc<ProjectTree>)` are additive. `refresh`
and `start` are unchanged.

For a whole-worktree pass (the first status, `Refresh::all`, a `.gitignore` change, more
than 256 changed paths) with untracked files enabled, the pass splits into three parts:

1. **Tracked files:** gix's `index_worktree` with directory walking disabled (stat compare,
   content check when racy), as before.
2. **Untracked files:** a merge of the tree's pre-order entries with the index's sorted,
   de-duplicated paths (`src/untracked.rs`). This runs on a scoped thread in parallel
   with step 1:
   - a non-ignored file or symlink not in the index is untracked;
   - a directory with index entries below it is descended into;
   - a directory without index entries is listed once in the default mode if it contains
     any non-ignored file at any depth, or file by file with `-uall`. Empty and
     ignored-only directories are not listed;
   - gitlinks (submodules) are left to step 1;
   - a `.git` file (linked worktree, submodule) is never listed.
3. **Scoped gix walk** for what the tree cannot answer. These are directories the tree did
   not load (lazy, depth-limited, or `UNLOADED` such as `deps/`, `_build/` and
   `node_modules/` when they are not ignored). They also include directories that hold a
   name the tree skips (`.git`, `.hg`, `.svn`, `.jj`), meaning a nested repository or
   another VCS: one `lstat` per skipped name per directory. gix walks only those,
   pathspec-limited. With more than 256 such directories, the full walk is used.

The results are merged, sorted, and de-duplicated by path; tracked entries come first.

**Fallback to the full gix walk** happens whenever the tree cannot give exactly git's answer:
- a different root (compared after canonicalising);
- a truncated tree;
- skipped non-UTF-8 names;
- ide-fs ignore settings that are not git's (`ignore_files` off, global excludes not
  `FromGitConfig`, `.ignore` files present while `dot_ignore` is on);
- `core.ignoreCase`, or a tree whose case sensitivity differs.

Case-insensitive index lookups are not implemented yet and are a follow-up.

**Freshness in the service.** The tree is used only while it is at least as new as the
ignore rules. A change in the git dir that forces everything (`info/exclude`, `config`,
watcher overflow) and `worktree_rescan` mark it stale. The next `tree_changed` marks it
current again, and gix walks until then. `.gitignore` edits are worktree files, so ide-fs
re-applies them and publishes `WorkspaceEvent::Tree` before the `Changes` batch. The GUI
forwards both in that order.

## Equivalence
- **Fixtures:** every status test (`tests/status_parity.rs` and the shared `status()` helper
  used by every test) asserts that the tree path equals gix's full path, and that the tree
  path was actually taken.
- **Randomized** (`tests/untracked_tree.rs`, xorshift seeds; `P02_CASES`, 40 by default): the
  generated repositories cover
  - nested `.gitignore` files with negation;
  - tracked files inside ignored directories;
  - deleted tracked directories refilled with new files;
  - empty and ignored-only directories;
  - nested repositories, a `.hg` directory and symlinks;
  - unloaded `deps/`/`_build/`/`node_modules/`;
  - both untracked modes.

  **git is the oracle.** 300 seeds × 2 modes = 600 cases: the tree path matched git in all
  600.
- **No writes** (ADR 0223 test, extended): the tree walk, `refresh_with_tree` in every
  untracked mode, and a service run with `start_with_tree`, `tree_changed`,
  `worktree_rescan` and `.gitignore` events all leave mtimes, lengths and contents
  unchanged, with no file-system events.

### A gix difference found on the way
In 13 of the 600 cases, all in the default (collapsed) mode, gix 0.91's own walk differs from
git, and the tree path matches git. Minimal reproduction:

```text
.gitignore: *.log        (tracked; one tracked file t)
a/c.txt                  untracked
a/b/x.log                ignored, in a subdirectory of the untracked a/
git status:  ? a/        (collapsed)
gix dirwalk: ?? a/c.txt  (not collapsed)
```

With the ignored file directly in `a/`, or with no ignored file, gix collapses `a/` as git
does. Callers of the tree path therefore get git's answer. The plain `refresh` path keeps
gix's behaviour. Reporting this upstream to gix is left to the lead.

## Measurements
Synthetic 100k repository (100,001 tracked, 81 changes; the script from docs/perf/c-09-git.md,
see the note there on its octal bug).
Command: `cargo run --release -p ide-git --example status_vs_git -- <repo> 21`.
Values are the median (min–max).

| | Before (gix full walk) | **After (tree)** | git |
|---|---|---|---|
| First status, load 3–6 | 63.9 ms (62.4–74.7) | **37.3 ms (35.6–41.9)** | 50.0 ms (48.0–56.9) |
| First status, load 9.5 | 67.8 ms (66.6–81.4) | **38.7 ms (37.3–44.2)** | 64.0 ms (55.6–139.6) |
| ide-fs walk (already paid by the file tree) | — | 28.3–30.3 ms | — |

Split of the tree path:
- index read: 11.0 ms;
- HEAD-tree diff: 29.2 ms, in parallel;
- tracked stat pass: 17.4 ms;
- scoped directories: 0.

Phoenix checkout copy (1.5k files):
- stat-dirty: tree 11.6 ms, gix 11.7 ms, git 68.9 ms;
- after `update-index --refresh`:
  - tree: 1.34 ms (1.24–2.19);
  - gix: 3.14 ms (min 2.06);
  - git: 3.03 ms.

The tree's walk is not counted in the "after" column. The GUI walks the project for the
file tree whether or not git is present, and passes the same `Arc<ProjectTree>`. A caller
with no tree keeps `refresh`. Walk plus status (≈ 67 ms) is no faster than gix alone, so a
caller should not walk only for git.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Tree merge + scoped gix walk for unknown directories** | 37 ms vs 64 ms on 100k; a second walk avoided entirely when the tree loaded everything | Additive API; exact fallback rules; git-oracle randomized test | Badges for untracked files arrive with the first status |
| B. gix full walk, tuned (more threads, `emit_collapsed`) | The walk is I/O-bound on `getdents`; at most a few ms | No new code | — |
| C. Persistent untracked cache (git's `UNTR` index extension) | Fast on every run after the first | Writes the index, which ADR 0223 forbids; gix's support is partial | — |
| D. Trust the tree everywhere, no scoped walk | Slightly faster | Wrong for `deps/` (not loaded) and nested repositories | Missing or extra `??` badges |

## Consequences
- The GUI passes the tree (checklist in `crates/ide-git/README.md`).
- `RefreshStats` gains `untracked_from_tree` and `scoped_dirs`.
- Case-insensitive file systems (`core.ignoreCase`, the default on macOS and Windows) fall
  back to the full walk until icase index lookups are added. That follow-up is needed for
  the gain on those platforms.

## How to overrule
Call `refresh` / `start` instead of the `_with_tree` variants; nothing else changes.
