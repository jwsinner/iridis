# 1272 — A change that could lie in several places is placed where the typing happened

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Z, under spec §13.0 · **Tickets:** hardening Z (review of batch U, finding 3, and one more case found while testing it) · **Related:** ADRs 1221, 1229

## Context
`vim::diff` finds the longest common prefix, then suffix. When the inserted text matches the
text next to it, the change could lie in several places, and the prefix puts it as far right
as it can. Two places took that as where it happened:

- **ADR 1229's narrowing of an input method's commit.** `aé`, caret before `é`, commit `é`:
  narrowed to an insertion at 3, right of the caret, so the insert session (ADR 1221) took it
  for an IDE edit after its typing and recorded nothing: `j.` put in nothing, `3i` gave one
  copy. Also `xay` with `ab` before `a`, `the tea` with `t` before `tea`, 漢 between 漢s.
- **The insert record at Esc (`insert::record_span`).** Found while writing the tests above:
  typing `a` before `a` (no input method) recorded "replace one character with `aa`", so `.`
  on `xy` gave `aay` instead of `axy`: `.` overwrote the user's `x`. `the tea` with `t` typed
  before `tea`, then `.` on `the sea`, gave `the ttea`.

On main `vim::tests::hz::dot_and_counts_after_a_commit_next_to_matching_text` failed 36 of
44 cases.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Slide the diffed change left, one character at a time, while the moved change is the same text and it lies past where typing happened (the editor's caret after a commit; the session's start at Esc)** | O(1) per character moved, only when the text repeats there | `.` and counts repeat what was typed | — | none known: every placement slid through gives the same text |
| B. Cap the common prefix at the caret before the commit | none | — | — | the caret before the commit is not known to the adapter (the event comes after) |
| C. Fix gpui-base to report the commit's range (ADR 1229 B) | — | the right fix for the commit | — | upstream; the record at Esc still needs A |

## Decision
**A**: `engine::slide_left(a, b, change, go)`; `narrow_edit` takes the editor's caret after
the edit and slides while the change ends past it; `record_span` slides while the change
starts after the session's start.

## Consequences
- **Tests:** `vim::tests::hz::dot_and_counts_after_a_commit_next_to_matching_text` (11 cases,
  4 typed, 7 committed; native and engine typing; LF and CRLF). The fuzz test commits `a`,
  `é` and clusters next to matching text.
- Upstream issue worth filing (as for ADR 1229): gpui-base reporting an input method's commit
  as an edit over the whole text.
