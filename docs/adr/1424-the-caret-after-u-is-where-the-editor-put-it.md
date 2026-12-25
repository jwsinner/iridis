# 1424 — After `u` or `<C-r>` the caret is where the editor's undo put it, snapped to a character

**Status:** accepted
**Date:** 2026-12-25 · **Decided by:** implementing agent for hardening batch AO, under spec §13.0 · **Tickets:** hardening AO (found while fixing finding 3) · **Related:** ADRs 1420, 0672

## Context
The engine keeps the caret it expects after its own command (`expected`), so that a caret
report from the editor that matches it is not taken for a move by the user (a click). After
`u` the editor puts the caret at the start of the text it took back; when that place was
also the engine's expected caret from before, the report was taken as the engine's own and
the caret was not snapped to a character: after `Az<Esc>u` on `ab` the caret was on the
line break (`ab¦`), where Vim's is on `b`. With ADR 1420's exact undo count this case
became common: the test
`vim::tests::hao::u_that_takes_back_text_at_a_line_end_leaves_the_caret_on_a_character`
fails 12 of 20 runs with the branch's count and this ADR's one line removed.

## Research
- `:help u`: in normal mode the caret is on a character, never past the line's end.
- Vim 9.1 (tmux) for each case of the test (`A`, `u<C-r>u`, the last line, CRLF).

## Decision
When the engine emits an undo or a redo it forgets its expected caret (`expected = None`),
so the editor's caret after it is adopted and snapped as a caret the engine did not place.

## Consequences
- **Tests:** the test above, native and engine typing, LF and CRLF.
- **Known difference kept (listed in `docs/alpha/vim-mode.md`):** after `u` the caret is at
  the start of the text taken back, where Vim's goes back to where it was before the change
  when the change began elsewhere on the line (`VIM_UNDO`'s `CARET_DIFFERS`: three of 21
  results, the text the same).
