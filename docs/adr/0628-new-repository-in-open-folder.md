# 0628 — A repository created in an open folder is picked up: one `stat` of `<root>/.git` every 3 s while the folder has none

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0223, 0263

## Context
The new-project journey commits from the TERMINAL: `git init`, `git add`, `git commit`.
The status bar, file badges and CHANGES view never showed the new repository until the
folder was reopened.

Discovery runs once per folder open. The file watcher drops `<root>/.git` and everything
under it: it is in the walk's skip list, so it never enters the tree.

## Research
- **VS Code** watches for `.git` appearing in workspace folders, and a `git init` in its
  terminal shows up in the SCM view within a second or two.
- **IntelliJ** prompts, or detects on VCS root scan, after a `git init`.
- **Letting `<root>/.git` through the watcher filter** would also insert it into the
  project tree, which `ide-fs` keeps out by design. Fixing that is a wider change in a
  shared crate.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. While discovery found no repository (and no `.git` existed then), stat `<root>/.git` off the UI thread every 3 s; when it appears, discover again** | One `stat` per 3 s, only in folders without git | Picked up within about 3 s | — | A repository created in a parent folder is not noticed (reopen) |
| B. Watcher exception for `<root>/.git` | Zero polling | — | — | Touches `ide-fs` tree semantics |
| C. Rediscover on window focus only | — | Not after a terminal command inside the IDE | — | — |

## Decision
- **A** (`GitUi::no_repo_poll`).
- The poll stops when the folder changes, when trust changes, or when the repository is
  found.
- No poll starts when a `.git` exists but is not a repository: nothing would change by
  itself.

## Consequences
- The new-project journey's last step passes: git shows 0 changes about 3 s after the
  commit.

## How to overrule
Remove `git_poll_for_repository` from `workspace_git.rs`.
