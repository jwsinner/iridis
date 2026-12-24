# 1396 — A counted `R` ending in a line break at the text's end, and a block's keywords next to a wide character

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AL, under spec §13.0 · **Tickets:** hardening AL (found by the random-keys test) · **Related:** ADRs 1354, 1358

## Context
Batch AL's new keys moved the random-keys test's sequences, and it found two panics, both
from before this batch:
- **`replaced_end`.** `2Rab<CR><Esc>` at the end of the text: after the typed line break
  the caret is on the empty last line, past the end of the line `replaced_end` measured, so
  the copies' edit ran from the caret back to that line's end, a range whose end came before
  its start. The simulator's editor panicked (main:
  `vim::tests::hal::a_counted_r_ending_in_a_line_break_at_the_end_of_the_text`, 12 of 12
  runs); the app's would have taken the line break as the text to replace.
- **`keyword_at`.** `ae`/`ie` (a `do`…`end` block found by keywords) look for `do`,
  `fn` and `end` at each `d`, `f` and `e`; before a character of more than one byte
  (`d🇩`) the keyword's end fell inside it, and the slice panicked (main:
  `a_keyword_block_next_to_a_wide_character_never_panics`).

## Research
- `:help R`: a line break typed in Replace mode is put in, and the count's copies too.
  Vim 9.1 (tmux): `2Rab<CR><Esc>` on an empty text gives `ab\nab\n` with the caret on the
  empty last line.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `replaced_end` returns the caret when it is at or past the line's end; `keyword_at` gives up when the keyword's end is not on a character boundary (`Text::is_char_boundary`)** | one compare each | two guards | — | — |
| B. Catch the panic | — | hides the next one | — | — |

## Decision
**A.**

## Consequences
- **Tests:** the two tests above; the random-keys test keeps both sequences.
