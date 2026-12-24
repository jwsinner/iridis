# 1229 — An edit reported over the whole text is narrowed to what changed before Vim follows it

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (found by the honest simulator, ADR 1220) · **Related:** ADRs 1193, 1221

## Context
gpui-base reports an input method's commit as one edit over the whole text (`full_input_edit`
in `emit_change`). Marks, the jump list and `gv`'s selection follow an edit by its range,
so a commit in insert mode (Pinyin, Kotoeri, a dead key the platform composes) sent them all
to the file's start, and the insert session (ADR 1221) took the commit as an edit over its
span. On main: `gv` after a commit gave `"¦漢ab\ncd\nef"`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Narrow a whole-text edit to its common prefix and suffix (`vim::narrow_edit`)** | one pass over the text, for whole-text edits only (one per commit) | marks stay; `.` records the commit | — | — |
| B. Fix gpui-base to report the range | — | the right fix | — | an upstream change (listed to file) |
| C. Ignore whole-text edits in Vim | — | marks go stale instead | — | — |

## Decision
**A**, in `Editors::vim_observed`, which now gets the text before the event. Other edits
pass through unchanged.

## Consequences
- **Test:** `vim::tests::hu::an_input_methods_commit_in_insert_mode_keeps_marks`.
- Upstream issue worth filing: gpui-base reporting input method commits as a whole-text edit.
