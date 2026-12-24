# 1151 — Temporary files left by an interrupted save are swept: identical copies removed, others moved to the trash

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (JB-17, ZED-24) · **Related:** ADRs 1070–1079 (the safe writer and its temp names), 1092 (trash)

## Context
Every Iridis write goes through `ide_write`: a temp file `.<name>.<tag>-<pid>-<seq>` next to
the target, `fsync`, then rename. A crash or a power cut between the two leaves the temp
file. Nothing removed it, so it showed in the tree and in `git status` (unless ignored), and
a later crash added another.

## Decision
`ide_fs::delete::sweep` runs once after the project walk, off the UI thread, over the tree
and Iridis's own data and session folders. A file is a candidate only if all of these hold:
- its name has exactly that form, with a tag Iridis writes (`TAGS`) and a decimal pid and
  sequence;
- it is a regular file, not a link or a folder;
- it was last changed at least 10 minutes ago, so no save is still writing it;
- on Unix, its pid is not a running process. Windows, where the pid is not checked, waits 24
  hours instead.

A candidate whose bytes equal the file it was for holds nothing new and is removed. Any
other (a save cut short, or the full copy kept after an in-place write failed, which may be
the only whole copy of the text) goes to the trash, so the user can still get it back. A
notice says what was done and where the files went.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Name, age and pid proven; identical removed, others trashed** | One pass over names already walked | Stray files go away by themselves | One notice | None found: a user file never matches the name form |
| B. Delete every match | Same | Same | Same | Could delete the only whole copy of a file |
| C. Leave them and show them dimmed | None | Clutter remains, git sees them | — | Keeps growing after each crash |
| D. Write temps to a private folder instead | — | — | — | A rename across file systems is not atomic, so the temp file must sit next to its target |

## Consequences
- **Tests:** `delete::sweep::tests::only_iridis_names_parse`,
  `stale_copies_go_and_everything_else_stays` (Linux; a fake trash). The `mid-save` crash
  case plants two stale copies under a pid that has exited (one identical, one cut short)
  and a look-alike user file, ages them 11 minutes, restarts, and checks that the identical
  copy is removed, the cut-short one is in the run's scratch trash and the user's file stays.
- **ZED-24:** saves already run on the background executor (`editor::save`, ADR 1074 for
  Save All). iCloud Drive stays a founder check.
