# 1162 — An untracked folder holding only nested repositories is listed as git lists it

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (batch L follow-up) · **Related:** ADRs 0220, 0222, 0263

## Context
With untracked files collapsed (git's default, `-unormal`), `git status` lists the
highest untracked folder: `.worktrees/` for a folder that holds only a linked worktree.
gix's dirwalk (`CollapseDirectory`) does not collapse a folder that holds a nested
repository, so Iridis listed `.worktrees/b`. On main, a tree with five shapes gave these
lists:
- Iridis: `.worktrees/b`, `mixed/notes.txt`, `mixed/repo`, `outer/deeper/inner`,
  `pair/one`, `pair/two`, `vendor/lib_repo`;
- git: `.worktrees/`, `mixed/`, `outer/`, `pair/`, `vendor/lib_repo/`.

## Decision
After the walk, in collapsed mode only, each untracked entry is replaced by its highest
ancestor folder that has no index entries under it (`collapse_upward`). The list is then
sorted and deduplicated. This is git's rule: an untracked folder is listed once, at the
top. An untracked folder inside a tracked one (`vendor/lib_repo`) stays where it is. The
full-refresh and the watcher-driven partial refresh use the same pass, so a repository
created, filled or removed later gives the same list. `-uall` (every file) is unchanged.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Collapse upward after the walk (chosen)** | One index prefix lookup per untracked entry | Same list as `git status` | One row per untracked folder | — |
| B. Change gix's dirwalk options | — | — | — | No option collapses past a nested repository: the dirwalk reports it as an entry of its own, so this is upstream work |
| C. Ask `git status` | A process per refresh | Exact | — | ADR 0220 keeps status in process; git is the test oracle only |
| D. Leave it (main) | — | Lists that differ from git's | `.worktrees/b` | — |

## Tests
- `crates/ide-git/tests/status_parity.rs::folders_holding_only_nested_repositories_collapse_as_git_does`
  failed on main with the lists above. It now matches `git status --porcelain` in both
  modes (`-unormal`, `-uall`) and through partial refreshes: a repository created, a
  file written in it, and folders removed.
- `crates/ide-git/tests/discovery.rs::hidden_worktrees_and_edited_submodules` now
  expects `.worktrees`, as git lists it.
