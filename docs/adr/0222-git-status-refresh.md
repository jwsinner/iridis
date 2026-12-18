# 0222 — Status refresh: in-memory index with stat refresh, entry fingerprint, re-stat of rewritten entries, scoped partial refreshes; gix collapse fix

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-09 (core), under spec §13.0 · **Tickets:** C-09 · **Related:** ADRs 0220, 0223, 0224

## Context
After an external `git` command (C-09: "status refresh after external git commands"),
the status must be right again quickly, without re-reading everything. Most external
commands change only part of what status depends on:

- `git fetch` changes remote refs, which affect only ahead/behind;
- `git commit` changes `HEAD`, the index and the `HEAD` tree;
- another tool's `git status` rewrites `.git/index` with refreshed stat data and the
  same entries.

Most worktree edits touch one path.

## Research
What a refresh needs, by input (`Refresh{all, index, head, refs, worktree, paths}`):

| Changed | Recomputed |
|---|---|
| refs only | `HEAD` resolution, upstream ahead/behind (rev-walk with the other side hidden, capped at `ahead_behind_limit` = 10,000) |
| `HEAD` | the above, plus the `HEAD`-tree-vs-index diff if the tree id changed |
| index file | re-read. Then compare an **entry fingerprint**: xxh3 over path, id, mode and flags of every entry, *excluding stat data*. Same fingerprint: the entries are the same, only the stat data changed. Different: tree-vs-index plus a full worktree pass |
| worktree paths (≤ 256) | the index-to-worktree check and the untracked walk for those paths only, via `:(literal)` pathspecs, merged into the previous snapshot |
| `.gitignore`, `.gitattributes`, config, `info/exclude`, overflow | everything |

**Rewritten index with the same entries** (another tool's `git status`, or `git stash`,
`git checkout -- f`, `git reset --hard` with nothing to change in the index):
- The fingerprint says "same entries", but a worktree file may have been rewritten
  *together with* its index stat data (stash and checkout restore files).
- `restat_paths` therefore lists the entries whose stat data differs between the old and
  new index, and re-checks only those paths. If more than 256 differ, it does a full
  pass.

Measured: 0.19 ms on phoenix (1,488 files) and 8.1 ms on 100k files, against a full
status of 11.5 / 65 ms.

**Stat refresh in memory.** gix reports `NeedsUpdate` when the content matches but the
stat data does not; `git status` would write such entries back. We apply them to the
engine's **in-memory copy** of the index instead. Racily clean or stat-dirty files are
then hashed once per engine, not once per refresh, and `.git/index` is never written
(ADR 0223). That is why ide-git is 6× faster than `git --no-optional-locks status` on a
stat-dirty checkout.

**A gix behaviour difference found by the parity tests.** For a directory whose tracked
files were all deleted and which now holds new untracked files, git lists the new files
(a directory with index entries below it is never collapsed). gix 0.91 collapses it into
one `dir/` entry, even in a full walk. `fix_collapsed` re-walks just such directories
with `Untracked::Files` and collapses again at the highest directory with no index
entries below it. This matches git in `tests/status_parity.rs::worktree_and_index_changes`.
It is reported here; it was not reported upstream from this lane.

**Parity tests against git 2.43** (`tests/status_parity.rs`, porcelain v2 XY codes and
paths) cover:
- modified, added, deleted, renamed (staged), untracked, collapsed directories;
- ignore rules: nested `.gitignore`, negation, `info/exclude`, `core.excludesFile`,
  `-uall`;
- conflicts (all seven stage combinations), detached `HEAD`, unborn branch;
- executable bit and symlinks (Unix), submodules;
- partial refreshes giving the same result as a full one;
- ahead/behind against an upstream.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Scoped refresh by input + fingerprint + re-stat + in-memory stat refresh** | Fetch 0.015 ms; one path 0.7–1.3 ms; foreign `git status` 0.2–8 ms | One `Refresh` value per batch; merge rules tested against full refreshes | Badges settle within one debounce of the external command | Partial merges must equal full refreshes (tested) |
| B. Full status on every change | 11–65 ms per batch | Simplest | Same | Load on every save in large repos |
| C. Persist the refreshed index | Fastest re-reads | — | — | A repository write (C-09 forbids it) |

## Decision
Option A, in `StatusEngine::refresh(&Refresh)`. Snapshots are immutable
`Arc<Status>`s with a generation counter and `bases_changed` (whether the index or
`HEAD` content changed, so open files re-read their base).

## Reasoning
1. **Performance.** The common external commands cost far less than a full status, and
   no write is needed to keep later refreshes fast.
2. **Developer experience.** The service builds `Refresh` values from classified paths
   (ADR 0224). The engine can also be driven directly in tests.
3. **UI polish.** `bases_changed` is false for a foreign `git status`, so the gutter does
   not re-read its base or flicker.

## Consequences
- More than 256 changed worktree paths in one batch fall back to a full worktree pass.
- `fix_collapsed` can be deleted once gix matches git there. The parity test will tell.

## How to overrule
Send `Refresh::all()` on every batch.
