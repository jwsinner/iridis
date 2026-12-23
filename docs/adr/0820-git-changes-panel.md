# 0820 — CHANGES: a commit box on top, then Staged Changes and Changes sections (each with its side's letter), hover buttons per row and header, keyboard actions, discard behind a confirmation

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0320 (git in the GUI), 0812, 0821, 0826

## Context
C-09's CHANGES was a flat read-only list of files with porcelain `XY` letters. C-09b
adds staging, discarding and committing from it. The polish bar is IntelliJ's commit tool
window and Xcode's source-control navigator, without their cost.

## Research
- **VS Code / IntelliJ / Xcode / Zed.** All four separate staged from unstaged changes
  (IntelliJ with changelists or its staging area), put the message box above the lists,
  show per-row actions on hover and offer stage-all/unstage-all on the section header.
  A file that is partly staged appears in both sections.
- **Letters.** In a "Staged" section only the index letter means anything, in "Changes"
  only the worktree one. `MM` in both sections reads as noise (seen in the first
  screenshots). Untracked (`??`) and conflicted (`UU`, `AA`, …) rows keep both.
- **Discard.** The one destructive action; every tool asks first. Deleting an untracked
  file is named as such ("Delete Untracked…").
- **Cost.** The rows and section items are built off the UI thread with the badges
  (C-09's job); the list is a virtualised `uniform_list` of section items, so 10,000 changed
  files render only the visible rows.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Commit box, then Staged and Changes sections; hover buttons (Open File, Discard…, Stage/Unstage); header Stage All/Unstage All; context menu; keys** | Items built off-thread; virtual list | Same model as VS Code / IntelliJ staging | Familiar; counts per section | A partly staged file is listed twice (as in git) |
| B. One list with checkboxes (IntelliJ without staging area) | Same | Hides the index | Fewer rows | Diverges from what `git status` says |
| C. Keep the flat list and stage from the diff only | — | Slow for whole files | — | — |

## Decision
**A.** `git_ui::changes`:
- Header: branch button (Switch Branch…), refresh, a "…" menu (Switch Branch…, Create
  Branch…, Fetch, Pull, Push, Git Log, Stage All Changes, Unstage All, Amend Last Commit).
- The commit box (ADR 0821), then **Staged Changes** and **Changes** with count badges and
  Stage All / Unstage All on hover.
- Rows: the section's letter (both for untracked and conflicted), name, folder; hover
  buttons; the selected row keeps them visible. Click opens the diff (staged or unstaged
  side by section); the context menu adds Open Staged Changes, Reveal in Files.
- Keys in the list (`ChangesList` context): Enter opens, Space stages or unstages,
  Delete/Backspace discards (confirmation), Up/Down move.
- Discard asks in a dialog naming the file (or the count) and refuses a file whose tab
  has unsaved edits, so an edit is never lost silently.

## Consequences
- Every action is an explicit command; the list re-reads through the status service after
  each write (ADR 0826).
- The rows come from `git_ui::change_rows`, whose unit test builds them from a real
  repository; the screenshots in `docs/demo/img/c09b-changes-*.png` show the sections.

## How to overrule
The section split is `changes::items`; a flat list is one function away.
