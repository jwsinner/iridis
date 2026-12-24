# 1223 — The line-ending check undoes only when it has a conversion, and redoes only what it undid

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (found by the honest simulator, ADR 1220) · **Related:** ADRs 1112, 1222

## Context
The check (ADR 1112) undid every edit that put a bare `\n` in a CRLF file, then:

- with nothing to convert once diffed (an edit putting back the same text in a file of mixed
  endings: Select All then Paste), it redid the edit. The redo is an edit holding a bare
  `\n`, so the check ran again: undo, redo, without end, and the window froze. The simulator
  stopped with "the editor's events never settle".
- when the undo didn't bring the text before back (no older step), it redid. `u` after
  `dd` in such a file brings back a line ending in `\n`; the check's undo had nothing to
  undo, and its redo made the `dd` again: the line was gone after `u` (`"b\r\nc"`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Compute the conversion first; undo only when there is one; redo only when the undo changed the text** | one diff before the undo, which was made after it before | no loop; `u` stays undone | — | — |
| B. A re-entry guard on the check | — | the loop stops after one round, the redo still re-applies `dd` | — | — |
| C. Convert without undo, as a second step | — | an undo step the user didn't make | Undo takes two presses | — |

## Decision
**A**, in `Editors::match_line_endings`. A redo that restores the edit tells Vim to skip
the two events it caused.

## Consequences
- **Tests:** `vim::tests::hu::putting_back_the_same_text_in_a_mixed_file_settles` and
  `undo_bringing_back_a_bare_lf_line_stays_undone`.
- Upstream: gpui-base's Undo with no history propagates and changes nothing; a result saying
  whether it undid would let the check know without comparing texts.
