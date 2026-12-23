# 0812 — Whole files: `git add -A`, `git restore --staged` (`git rm --cached` before the first commit), `git restore --worktree`, `git clean -f -d` for untracked; literal pathspecs on stdin

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0810, 0811, 0813

## Context
CHANGES lists files; each row stages, unstages or discards, and the section headers do the
same for all of them. Paths can contain spaces, `*`, `:` (pathspec magic), a leading `-`,
or not be valid UTF-8, and there can be thousands of them.

## Research
- `git add -A -- <paths>` stages modifications, deletions and new files in one command;
  for a rename it needs both the old and the new path (CHANGES keeps `from_abs`).
- `git restore --staged` needs `HEAD`; before the first commit `git rm --cached -r -f -q`
  is the equivalent (`-f`: the file's content differs from the index, which is fine for
  `--cached`).
- `git restore --worktree` brings back the index version. Untracked files have none;
  `git clean -f -d -- <paths>` removes them (`-d` for untracked folders shown as one row).
- `--pathspec-from-file=- --pathspec-file-nul` (2.26 for `add`, `restore`) passes any path
  without a command-line length limit (32 K on Windows); `--literal-pathspecs` stops `*`
  and `:(...)` from meaning anything. `rm` and `clean` lack `--pathspec-from-file`; they
  get chunks of paths after `--`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. git commands as above; paths on stdin (NUL-separated) or chunked after `--`; literal** | One process per section action | Same result as the same command in a terminal | — | — |
| B. Write the index with gix | No process | Filters and `core.autocrlf` differ from git's `add` | — | Index format details (split index, untracked cache) |
| C. Paths on the command line | — | — | — | Windows length limit; magic characters |

## Decision
**A.** `stage_paths`, `unstage_paths`, `discard_paths` in `ide_git::write`. Discarding
asks for confirmation in the UI first (ADR 0820) and refuses a file whose open tab has
unsaved edits.

## Consequences
- `tests/writes.rs::whole_files_stage_unstage_and_discard` and
  `unstage_before_the_first_commit` compare with `git status --porcelain`.
- Discarding an untracked file deletes it; the confirmation says so.

## How to overrule
The three functions are the only callers of these commands.
