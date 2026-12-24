# 1354 — A count on `R` repeats the typed text, replacing as it goes

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (review of batch AE, finding 5) · **Related:** ADRs 1191, 1293

## Context
Insert mode's count (`3ix<Esc>`) put in copies at Esc; Replace mode's was dropped. On main
(`vim::tests::hah::a_count_on_r_repeats_the_text_replacing`, 32 of 36 runs): `3Rab<Esc>` on
`wxyz` gave `abyz` (Vim: `ababab`), `3Rab<CR>c<Esc>` on `wxyzwx` gave `ab` and `czwx` (Vim:
three copies with their line breaks), and `.` after it replaced once.

## Research
- `:help R`: "Enter Replace mode: each character you type replaces an existing character,
  starting with the character under the cursor. Repeat the entered text [count]-1 times."
- `:help i_CTRL-O`: a count given before the insert is dropped once `CTRL-O` is used.
- Vim 9.1 (tmux): `3Rab` on `wxyzwxyzwx` → `ababab` then `yzwx`; past the end the copies
  append (`3Rabc` on `wx` → `abcabcabc`); a line break in the text is put in, not replaced
  over; `.` repeats with the count; `3Rab<C-o>l<Esc>` → no copies; `ia<Esc>2R<BS>b<Esc>` →
  `bbxyz`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. At Esc (and in `.`'s replay) the copies replace the characters after the caret on its line, one edit, then append** | one edit for all copies | the insert's count code with the replaced span measured (`replaced_end`) | Vim's text | — |
| B. List it as a known difference | — | — | a Vim user's `3R` does something else silently | — |

## Decision
**A.** The copies replace as many characters (clusters) of the line as they hold outside line
breaks, never the line break at the end. The count is dropped after `<C-o>`, as for `i`.

## Consequences
- **Tests:** the test above (9 cases); the random-keys test's `3Rab<Esc>`, `2Rq<CR>z<Esc>`,
  `3Rx<C-o>l<Esc>j.`.
- Undo takes the copies back with the typed text (one change, as before).
