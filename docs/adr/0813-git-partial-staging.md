# 0813 — Hunks and lines: the new index text is merged from the diff the user saw, written with `hash-object -w --stdin --path` and `update-index --cacheinfo`; stale diffs are refused; discarding lines writes the file in place

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0221 (diffs), 0810, 0812, 0822, 0825

## Context
C-09b: stage and unstage hunks, and lines from the diff view; discard with confirmation.
The diff shown (ADR 0221: imara-diff, both texts in worktree form) is what the user
chose from, so the result must be exactly "those lines changed, nothing else".

## Research
- **`git apply --cached` with a generated patch** (what most GUIs do). The patch must
  carry context lines; a single line out of a hunk needs a hand-edited hunk header; CRLF,
  a missing final newline and `working-tree-encoding` all have to be expressed in patch
  form; and a patch can "fail to apply" when the index moved.
- **Merging texts.** The diff already holds the old text, the new text and the line
  mapping. Walking its hunks and keeping either side per chosen line gives the new index
  text directly (`merge(diff, sel, invert)`): stage = old text with the chosen changes
  applied; unstage and discard = new text with the chosen changes undone. No patch, so
  nothing to fail; one line is as easy as a hunk.
- **Writing the blob.** `git hash-object -w --stdin --path=<file>` applies git's own
  clean conversion for that path (`core.autocrlf`, `text`/`eol`, `ident`,
  `working-tree-encoding`; filter drivers only when trusted, ADR 0811). Then
  `git update-index --cacheinfo <mode>,<oid>,<path>` points the index at it, keeping the
  entry's mode (or the file's for a new entry). Two short processes.
- **Staleness.** Between showing a diff and the click, the index or the file may change
  (a terminal `git add`, a save). The index side (and `HEAD` for unstage, the file on disk
  for discard) is re-read and compared byte for byte with the diff's texts; any
  difference refuses with `ErrorKind::Stale` and the view recomputes.
- **BOM.** Iridis's texts are BOM-stripped; the BOM is put back if the index (or the
  new file) had one.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Merge from the diff; `hash-object` + `update-index`; refuse if stale; discard writes the file atomically** | Two processes; O(file) merge | Single lines work; git's own clean conversion | Never "patch does not apply" | None found in tests (CRLF, BOM, new file, no final newline) |
| B. `git apply --cached` with a generated patch | One process | Patch format edge cases | Apply failures | Lines need hand-built hunks |
| C. Write the index entry with gix | No process | Conversion must match git's exactly | — | Differences show as phantom changes |

## Decision
**A.** `stage_selection`, `unstage_selection`, `discard_selection` and `LineSelection`
(hunks, spans of diff lines, or editor rows via `LineSelection::rows`) in `ide_git::write`.
Unstaging every line of a file that is not in `HEAD` removes it from the index
(`git rm --cached`). Discarding lines runs no process: the file is written through a
temporary file and a rename.

## Consequences
- `tests/writes.rs::stage_a_hunk_commit_and_the_status_clears`,
  `lines_stage_unstage_and_discard`, `crlf_bom_and_new_files_stage_by_line` check the
  index and file bytes against expectations and `git diff`.
- Conflicted files, binary files and links are refused with a message (whole-file actions
  still work).

## How to overrule
Replace `write_index_blob` with `git apply --cached`; the selection model does not change.
