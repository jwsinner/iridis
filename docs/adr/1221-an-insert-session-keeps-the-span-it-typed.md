# 1221 — An insert session keeps the span it typed: edits touching it are typing, edits clear of it are the IDE's

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (review findings 1 and 3) · **Related:** ADRs 1220, hotfix 49924b6

## Context
`.` repeats an insert from a record made at Esc: the text between the session's start and
the cursor, against `at_start`, the text when typing began. The editor types the keys
itself (the engine hands them back), so the engine learns of the typing only from edit events.

- **Finding 1.** An IDE edit during the session (a format of the line above, a reload) moved
  `start` but not `at_start`, so the record read the start against the wrong text. On main:
  20 failed cases, e.g. `"a = 1\nxy = 1\nxy¦zq\n"` where `.` should put in `y`; before the
  hotfix 49924b6 it panicked inside 漢.
- **Finding 3.** Backspace past the insert start (`backspace=start`) was taken as an edit
  before the session and moved its start back, so `.` deleted the character after the cursor
  (`"ayc\nab¦y"`; 14 failed cases, and the next line break on CRLF text).

The engine cannot tell the two from offsets alone: both are edits it did not make, before or
at the start.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A span `{lo, hi, base_hi}` of what the session changed; an edit touching it is typing, one clear of it is made to `at_start` too** | O(1) per edit, plus the IDE edit's size applied to `at_start` | `.` repeats what was typed, Backspace before the start included | — | an IDE edit right at the caret counts as typing (as in Vim, where a completion inserts at the cursor) |
| B. Diff `at_start` against the text at Esc | O(n) per Esc | an IDE edit inside the typed text is still typing; the start is still wrong after a Backspace | — | — |
| C. Take every edit the engine didn't make as typing | O(1) | `.` repeats a format of the line above | — | main's finding 1 |
| D. Drop the record on any outside edit | O(1) | `.` does nothing after a reload | — | Backspace past the start is still lost |

## Decision
**A.** `Typed` in `vim/engine.rs` is set at the snapshot (nothing typed, at the start).
`InsertSession::observed` classes an edit by `Side::{Before, Touches, After}`: touching,
the span grows to cover it; before, `at_start` takes the edit and `start` and the span
shift; after, `at_start` takes it at the offset mapped back. The engine's own edits grow the
span in `edit()`. When the bookkeeping is out of step (never expected) the record starts over
from the text as it is (`restart`), so no offset points inside a character.

## Consequences
- **Tests:** `vim::tests::hu::an_ide_edit_mid_insert_leaves_what_dot_repeats` (5 cases ×
  native and engine typing × LF and CRLF) and `backspace_past_the_insert_start_then_dot`;
  the fuzz test's outside edits and `i<BS>y<Esc>j.`. The CRLF journey types Backspace past
  the start then `.` on a copy of the line (`# bs-ayc` twice).
- An IDE edit that lands exactly at the caret while typing is taken as typing and repeated.
