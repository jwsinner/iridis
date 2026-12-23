# 0816 — Branches: one `git for-each-ref` for names, upstreams and ahead/behind; `git switch` (`--track` for a remote branch), `git switch -c` after `check-ref-format`; git refuses what would lose changes

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0810, 0811, 0824

## Context
"Branches: switch, create, ahead/behind counts." The title bar and CHANGES already show the
current branch with ahead/behind from the in-process status (C-09, ADR 0320). The picker
needs every branch with its upstream and counts.

## Research
- `git for-each-ref --format=%(refname)%00%(HEAD)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(committerdate:unix)%00%(subject) refs/heads refs/remotes`
  gives everything in one process: `track` is `ahead N, behind M` or `gone`. git computes
  each count with a walk to the merge base, so long-diverged branches cost more; it runs
  once per picker open, off the UI thread (not measured separately: one process on a small
  repository is well under the picker's open time).
- gix could compute the same counts in-process, but the picker opens on a command, not
  per keystroke, and git's answer is the one the user sees in a terminal.
- `git switch <name>` refuses, with its own message, when local changes would be
  overwritten; Iridis passes that on rather than stashing for the user.
  `git switch --track origin/x` creates `x` tracking it.
- `git check-ref-format --branch <name>` gives git's own validity rules (no `..`, no
  `~^:?*[`, not `@`, …) without re-implementing them.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `for-each-ref` once per picker open; `switch`, `switch --track`, `switch -c`; names checked by git** | One process per open, off the UI thread | git's rules and messages | Ahead/behind per branch, current branch marked, ages | — |
| B. Counts in-process (gix revwalk) | No process | Second implementation | Same | Must equal git's counts |
| C. Stash automatically before switching | — | Surprising; stash conflicts | — | Data loss on a failed pop |

## Decision
**A.** `ide_git::refs::{branches, switch, create_branch, check_branch_name}`. The picker
lists local branches first (current first, then by tip date), then remote-tracking
branches, with `↑ahead ↓behind`, upstream and tip subject. The first row is
"Create Branch…" (a name dialog, checked by git before the switch).

## Consequences
- `tests/writes.rs::branches_switch_create_log_show_and_a_local_push` checks counts
  against a local bare remote, creating, switching, refusing a bad name (`bad..name`) and
  refusing a switch that would overwrite a change (git's message names the file).
- Switching is a write (one at a time, ADR 0826); the status service sees the new `HEAD`
  through its watcher (C-09).

## How to overrule
`refs::branches` is the only reader; the sort is in one place.
