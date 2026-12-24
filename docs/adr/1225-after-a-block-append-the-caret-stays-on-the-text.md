# 1225 — After `.` or a macro of a block `$A`, the caret rests on the last character appended

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (review finding 5) · **Related:** ADRs 1190, 1221

## Context
`:help v_b_A`: Esc after a block append leaves the cursor on the last character put on the
first line. Replaying the record (`.`, a macro) placed it at the block's end column, which
for `$A` is past the line's end: on main the caret sat on the line break (normal mode on
`\n`, or between `\r` and `\n`), 12 failed cases.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. For a block at the line ends, step back from the inserted text on the first line, as Esc does** | none | the caret is where Esc put it | — | — |
| B. Clamp the caret after every replay | a check per replay | hides other wrong placements | — | — |

## Decision
**A**, in `apply_record`: a block at the line ends uses `back_from_insert` on its first
line; another block keeps its column.

## Consequences
**Test:** `vim::tests::hu::dot_after_a_block_append_at_line_ends_leaves_the_caret_on_the_text`.
