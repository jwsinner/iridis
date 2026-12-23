# 0826 — One git write at a time, with its Cancel in CHANGES; reads run beside it; after each write the status service and an open diff view re-read; nothing on a timer

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0222 (status refresh), 0224 (service and watching), 0810, 0821

## Context
"Every write is an explicit command; nothing runs on a timer." "An external git command
refreshes the view (C-09 behaviour holds)." Two writes at once would race for
`index.lock` and fail with git's "Another git process seems to be running".

## Research
- git takes `index.lock` for every index write; a second writer fails rather than waits.
  Serialising in Iridis avoids showing that error for our own commands.
- The status service (ADR 0224) watches `.git` and the worktree; a write by Iridis's
  `git` is seen exactly like one from the terminal. Asking for a refresh right after the
  write only makes it sooner.
- Reads (`blame`, `log`, `for-each-ref`, `show`) use `GIT_OPTIONAL_LOCKS=0` and take no lock.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One write at a time (a second is refused with "Git is busy: …"), Cancel in CHANGES; reads concurrent; refresh after** | No queue | Predictable | Busy state visible where the user acts | — |
| B. A queue of writes | — | Stale queued writes | Harder to cancel | Writes on changed state |
| C. No serialisation | — | `index.lock` errors | — | — |

## Decision
**A.** `GitOps::busy` holds the running write's label and `Cancel`; the commit box shows the
spinner and Cancel for any write. After the write: `git_refresh` (C-09's service), an open
diff view recomputes, and blamed files are blamed again after a commit.

## Consequences
- Paired status-refresh runs (docs/progress.md, C-09b) show the read path unchanged.
- The status service sees Iridis's own git commands as it sees a terminal's
  (`tests/writes.rs::the_service_sees_commands_run_through_ide_git`); C-09's watcher tests
  still cover commands run outside Iridis.

## How to overrule
Replace `busy` with a queue in `git_write`.
