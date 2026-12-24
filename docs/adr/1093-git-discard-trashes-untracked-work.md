# 1093 — Git Discard moves untracked work to the trash: exactly what `git clean -f -d` would remove

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch J, under spec §13.0 · **Tickets:** hardening J, VSC-19 (im1) · **Related:** ADRs 0812, 0813, 1090, 1092

## Context
VSC-19 (microsoft/vscode#32459, "Discard All Changes considered harmful") is about users
who lost untracked files. Our Discard asked first ("Delete the untracked x?"), then ran
`git clean -f -d`, which deletes permanently. Discarding tracked changes is a different
case: git has the content (the index, `HEAD`), and the dialog says what will be lost.

## Research
- `git clean -f -d -- <paths>` removes untracked files and folders. It leaves ignored
  files (without `-x`) and nested repositories (without a second `-f`). For a folder that
  holds an ignored file, it removes the untracked files one by one and keeps the folder.
- `git clean -n -d` (dry run) prints exactly that set as "Would remove <path>", with
  folders ending in `/`. Names are C-quoted when unusual (`"`, `\`, control characters).
  Our CLI already sets `core.quotePath=false`, so non-ASCII names are printed as is.
- VS Code since #32459: Discard of untracked files moves them to the OS trash where
  possible.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Dry run `git clean -n -d`, then move each listed path to the trash; tracked paths restored as before** | One more short git process | ~120 lines in `ide-git::write`; git's rules stay git's | Untracked work comes back with Undo or from the OS trash | — |
| B. Trash each untracked path as listed in CHANGES | No dry run | Smaller | Like A | A collapsed folder would take its ignored files and nested repositories with it: not what Discard did before |
| C. Leave Discard permanent | — | — | — | VSC-19 stays open |

## Decision
**A.**
- `write::discard_paths_to_trash(cli, tracked, untracked, &Trash, cancel)` restores tracked
  paths (`git restore --worktree`), lists the untracked set with `clean_candidates` (the
  dry run, unquoted), and moves each listed path to the trash.
- It returns `TrashedDiscard { trashed, not_trashed }`. The trashed items are one Undo
  entry, as a Move to Trash is (ADR 1092), and the open tabs of those files are closed and
  kept. The notice reads "Moved new.ex to the Trash · Undo", or "Discarded the changes to
  3 files (1 untracked moved to the Trash) · Undo".
- Paths that can't go to the trash are left alone. The user is asked "Delete Permanently"
  (git clean on just those), and told why and that it cannot be undone.
- The confirmation now says "Move the untracked x to the Trash?" For tracked changes it is
  unchanged.
- `discard_paths` (git clean) is kept for the permanent case.

## Consequences
- The test `discard_moves_untracked_work_to_the_trash` in `crates/ide-git/tests/writes.rs`
  (Linux, scratch trash) covers: a file with `"` in its name, a whole untracked folder, a
  folder with an ignored file (only the untracked file goes), and a nested repository
  (left alone). Tracked changes are restored, and everything trashed is restored. The
  parser has a unit test for C-quoted names.
- Discarding still refuses files with unsaved edits (unchanged).
