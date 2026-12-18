# 0141 — Project tree: flat pre-order arena, stable entry IDs, immutable snapshots, flagged stubs for deps, build and ignored folders

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent reviews) · **Tickets:** B-03, B-04, B-06

## Context
B-03: results "suitable for a virtualized tree" with incremental updates; ED-04: `deps/`
and `_build/` excluded from ordinary search but available on request. tickets §3.4:
interned `u32` IDs, arenas, sorted arrays. The demo's `ProjectTree` (ADR 0034) is a
pre-order `Vec<Entry>` with `parent` and `subtree_end`; the GUI keys its expansion state
by entry *index*, which changes whenever anything above it changes.

## Research
- Updating a pre-order array in place (insert/remove a subtree) is an O(n) memmove plus
  index fix-ups; rebuilding by copying the unchanged parts is also O(n) but simpler and
  yields a new value — which is what a UI on another thread needs anyway (a snapshot it can
  read without locks). Measured: `refresh_one_dir` on the 10k-entry fixture ≈ 12M
  instructions (≈ 3 ms), of which the re-listed directory is a small part.
- Matching old and new children by (kind, name) in display order is a merge join: both
  sides are sorted with the same comparator, so IDs carry over in O(children).
- VS Code and Zed show git-ignored files dimmed and lazily load folders like
  `node_modules`; users expect to see `deps/` exists without paying for walking it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Immutable `ProjectTree` snapshots; `refresh(dirty dirs)` copies unchanged subtrees and re-lists dirty ones; `EntryId` per path kept across refreshes; deps/build/ignored/lazy/symlinked dirs listed as flagged `UNLOADED` stubs, walked on request** | O(entries) memory work + I/O of dirty dirs per batch; `Arc` publish, no locks | One code path for walk and refresh; IDs make UI state trivial (`HashSet<EntryId>`) | Selection/expansion survive changes; deps visible, dimmed | O(n) per batch (≈ 30 ms CPU per refresh on 100k entries, background thread) |
| B. Mutable tree with in-place splices, UI locks it | O(changed) for leaf edits | Index fix-up code; lock or message protocol with the UI | Same | Locks on the UI path (§3.4) |
| C. Node graph (`Vec<Node>` with child vectors) | Per-node allocation; visible-row computation walks pointers | Familiar | Same | Violates §3.4 defaults |
| D. Hide deps/_build/ignored entirely (demo behaviour) | Cheapest | Simple | Users cannot see or open deps | ED-04 says "available on request" |

## Decision
Option A.
- `Entry` (24 bytes): name range, `parent`, `subtree_end`, `id: EntryId`, `depth`,
  `is_dir`, `flags` (`IGNORED`, `DEPENDENCY`, `BUILD`, `UNLOADED`, `SYMLINK`).
- Not listed at all: `.git`, `.hg`, `.svn`, `.jj` (`skip_dirs`). Listed but not walked
  until `load_subtree`: the root's `deps/` (`DEPENDENCY`) and `_build/` (`BUILD`), ignored
  directories, symlinked directories (no cycles), `node_modules`, `.elixir_ls`, `.expert`
  (`lazy_dirs`), anything beyond `max_depth`. Ignored files are listed with `IGNORED`
  (`show_ignored: false` drops them). Flags inherit downwards inside a loaded subtree.
- `file_count()`/`file_rel_path()` (quick-open, search) list only ordinary files: not
  ignored, not dependency, not build.
- `dirty_for(path)` maps a watcher path to the directory to refresh (`Shallow`; `Deep` for
  a changed `.gitignore`/`.ignore`); paths under unloaded or skipped directories map to
  nothing.

## Reasoning
1. **Performance.** Snapshots cost one O(n) copy per debounced batch on a background
  thread and nothing on the UI thread; the walk itself never descends into `deps/` or
  `_build/` unless asked.
2. **Developer experience.** One builder handles the first walk, shallow refreshes, deep
  rescans and lazy loads; invariants (pre-order, `subtree_end`, ID table) are checked by
  a test helper after refreshes.
3. **UI polish.** Stable IDs keep the user's expanded folders and selection across file
  system changes; `deps/` is visible and dimmed instead of missing.

## Consequences
- The GUI must render flags and load stubs on expand (crate README, "GUI integration");
  until then `deps/` and `_build/` show as empty folders (or the GUI passes the one-line
  `WalkOptions` from the README to keep the demo look).
- An O(changed) refresh (chunked arena or per-directory segments) is a later optimization
  if 100k+ trees show refresh cost in traces.

## How to overrule
Hiding deps again is `WalkOptions { skip_dirs: + ["deps", "_build"] }`; a mutable tree
would replace `refresh` behind the same read API.
