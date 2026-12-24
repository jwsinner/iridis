# 1173 — Stage All stages the rest when a listed file is gone since the status

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch P, under spec §13.0 · **Tickets:** hardening P (found by the soak, ADR 1171) · **Related:** C-09b, ADRs 1170, 1171

## Context
The 30-minute soak on main's binary failed in cycle 7. **Git: Stage All Changes** said
"Git: fatal: pathspec 'lib/hexpm/accounts/soak_teams.ex' did not match any files" and
staged nothing. The generate area had renamed `Hexpm.Accounts.Organizations` (which moves
its file to `soak_teams.ex`) and undone the rename a few seconds before. The Changes list
still had the moved file as untracked, and Stage All passes the list's paths to
`git add -A --pathspec-from-file`.

`git add` refuses the whole command when one pathspec matches nothing in the index or the
working tree. An untracked file that is deleted again before the status catches up is such
a path. A user meets it when a tool (a generator, `mix format`, a build step, a refactoring
undone) makes and removes a file, and they press Stage All within the status's debounce.

## Research
- `git add --ignore-missing` exists only with `--dry-run`. `--ignore-errors` covers files
  that cannot be read, not unmatched pathspecs.
- `git rm --cached --ignore-unmatch` removes matching index entries and exits 0 when
  nothing matches. For a tracked file that is gone from the disk it stages the deletion,
  which is what `git add -A` does for it. For an untracked file that is gone it does
  nothing.
- VS Code's Git extension stages with `git add -A -- <paths>`, so it meets the same error
  in the same case.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Split the paths: those on disk to `git add -A`, those missing to `git rm --cached --ignore-unmatch`** | one more git call, only when a path is missing (one `lstat` per path) | Stage All works | no error for a file the user cannot see any more | a file deleted between the check and the call still fails, as now |
| B. Refresh the status, then stage | a full status before every stage (100s of ms on a big repo) | works | a delay on every click | the same race, narrower |
| C. Retry without the path git names | a second call | works | — | parses git's message, which is translated |
| D. `git add -A` with no pathspec | one call | stages files the list did not show (ignored-rule changes, a nested repo) | — | stages more than the user saw |

## Decision
**A**, in `ide-git`'s `write::stage_paths`, which Stage All and the file and section stage
commands share. A path that is not valid for the OS is treated as present, so `git add`
judges it as before.

## Consequences
- **Test:** `ide-git/tests/writes.rs::paths_gone_since_the_status_still_stage_the_rest`
  (main: "fatal: pathspec 'lib/made.ex' did not match any files"). The soak's git area
  stages after a rename is undone every cycle.
- Unstage is unchanged (`git restore --staged`): the paths it is given are in the index,
  unless something outside Iridis unstaged them first.
