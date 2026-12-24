# 1390 — `.` of an `R` stops replacing at the line's end

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AL, under spec §13.0 · **Tickets:** hardening AL (review of batch AH, finding 1) · **Related:** ADRs 1320, 1354

## Context
`.` after `R` replays the typed text over the characters after the caret. The replay
measured the characters to replace up to the end of the text, not of the line, so on a line
shorter than the typed text it replaced the line break and the next line too. On main
(`vim::tests::hal::dot_of_r_on_a_shorter_line_keeps_the_line_break_and_the_next_line`, 28
of 32 runs) `Rabcd<Esc>j0.` on `wxyzw\nqr\nst` gave `abcdw\nabc¦dt`: the line break and
the next line's first character were gone.

## Research
- `:help R`: "each character you type replaces an existing character … If you type past the
  end of the line, the characters are appended." A line break is never replaced.
- Vim 9.1 (tmux, one key at a time): `Rabcd<Esc>j0.` on `wxyzw\nqr\nst` gives
  `abcdw\nabc¦d\nst`; `2Rab<CR><Esc>.` puts in the line breaks it typed and keeps the others.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The replay's forward walk stops at the caret line's end** | one bound per replay | one line in `apply_record` | — | — |
| B. Replay the keys one by one in Replace mode | one edit per key | a second Replace path | — | the undo step per key (ADR 1356) |

## Decision
**A.**

## Consequences
- **Tests:** the test above (8 cases, native and engine typing, LF and CRLF) and a property
  test, `dot_of_any_replace_changes_only_its_own_line` (60 seeds of random lines, keys and
  targets, in the four ways; main: 52 runs failed); the random-keys test types `Rab<Esc>j0.`,
  `2Rab<CR><Esc>.`; journey `vim-mode`, step "<C-o> then a long macro, and . of R on a
  shorter line" (main: failed, line 4's line break and line 5 gone).
