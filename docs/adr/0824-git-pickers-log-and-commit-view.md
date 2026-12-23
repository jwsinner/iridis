# 0824 — Switch Branch… and Git Log / File History reuse the palette picker (500 commits, `--follow` for a file); a commit opens in the diff view at the file it came from

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0816, 0822, 0823

## Context
Branch switching needs a list to choose from; blame's "click to see the commit's diff"
needs a commit view; a log is the natural way to reach older commits.

## Research
- The palette picker already does fuzzy matching, keyboard navigation, disabled rows with
  a reason and a right-hand hint. Two new modes (`Branches`, `GitLog`) are a few lines.
- `git log -z --format=%H%x1f%an%x1f%at%x1f%s -n 500` stops after 500 commits, so its
  cost does not grow with the repository's history; 500 is more than a picker is useful for (IntelliJ's log is a full tool
  window; that is a larger feature, not C-09b). `--follow -- <file>` gives a file's history
  across renames.
- `git show --no-color --no-ext-diff --no-textconv -M --patch -m --first-parent --format=… <id>`
  gives the header and the patch (a merge against its first parent); the diff view already renders multi-file patches.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Picker modes for branches and commits; commit diff in the diff view, scrolled to the file** | One process per open | One familiar picker | Consistent with Go to File | No graph |
| B. A log tool window with a graph | More rendering | — | IntelliJ-level | Out of scope |
| C. Open commits in a terminal `git show` | — | No navigation | Raw text | — |

## Decision
**A.** `PickerMode::Branches` ("Switch to branch…") and `PickerMode::GitLog` ("Show
commit…") with `Payload::Git(GitPick)`. Picking a commit runs `refs::show` and opens
`diff_view::Kind::Commit`, scrolled to the file it was opened from (blame or File
History). Both pickers work in untrusted folders (they only read).

## Consequences
- A commit graph and a full log tool window are not part of C-09b (listed as not landed).

## How to overrule
The picker modes are enum variants; a log window would reuse `refs::log`.
