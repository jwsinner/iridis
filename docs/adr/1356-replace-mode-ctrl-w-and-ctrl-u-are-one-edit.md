# 1356 — Replace mode's `<C-w>` and `<C-u>` are one edit; a change that ends where it began leaves no undo step (amends 1321)

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (review of batch AE, finding 7) · **Related:** ADRs 1191, 1293, 1321, 1323; amends 1321

## Context
ADR 1321 made Replace mode's `<C-w>` and `<C-u>` take back one Backspace at a time, each an
edit and an undo step. gpui-base keeps 1000 undo steps (`MAX_UNDO_TRANSACTIONS`); Esc
collapses a change's steps into one by undoing them back to the text before it and putting
the result back. After `R`, 600 characters and `<C-u>` (1200 steps) the oldest steps were
gone, the collapse could not reach the text before the change, and `u` brought back an `x`.
On main (`vim::tests::hah::ctrl_u_in_replace_mode_after_many_characters_is_one_edit`) the
change's collapse failed (`failed_collapses` 1, expected 0), and `u` after Esc left one `x`
and 699 `y` in place of 700 `y`, with engine and native typing.

While fixing it: with `<C-u>` one edit, the text at Esc is the text before the change, and
the collapse skipped such a change (nothing to redo), leaving its 601 steps in the editor's
undo; `u` then took back only the `<C-u>` and brought the 600 `x` back (the fix's first
try). And a macro that replaced a character by the same one (`r-` on `-`) counted that as
an undo step although gpui-base records none, so once such changes were collapsed, a
runaway macro's collapse (ADR 1290) undid one step too many
(`hr::a_runaway_macro_stops_and_gives_the_keys_back`). On main the short cases
(`iz<Esc>iqq<BS><BS><Esc>u`, `RXY<C-u><Esc>u`) came out as in Vim; the test keeps them.

## Research
- `:help Replace-mode`: "If you delete characters in Replace mode (with <BS>, CTRL-W, or
  CTRL-U), what happens is that you delete the changes." Vim 9.1 (tmux): `RXY<C-u>` on
  `xx a¦bcd ef` gives `xx abcd ef` with the caret on `b`; `u` then is a visible no-op.
- gpui-base (`crates/gpui-base`, the editor's undo manager): an edit that changes nothing is
  not recorded and does not clear redo; the steps are capped at 1000.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Keep one edit per character (ADR 1321) and raise or bypass the cap | 1200 undo steps for one key | an editor setting for a Vim key | — | the cap guards memory |
| **B. Work out the whole put-back on a copy of the text and make one edit from the start of the span to the caret** | one edit | the stack logic unchanged, only its output | the same text and caret | — |

And for a change that ends where it began: (i) leave the steps (main), (ii) **undo them back
to the text before it and record nothing**, (iii) record an empty undo step (gpui-base cannot).

## Decision
**B** and **(ii)**. Edits that replace a range with the same text, as the first edit of a
key, are not counted as steps.

## Consequences
- **Tests:** the test above (`<C-u>` and `<C-w>` after 600 characters, native and engine
  typing; ADR 1321's cases still hold; `u` after a change taken back; the runaway-macro test
  `hr::a_runaway_macro_stops_and_gives_the_keys_back` still passes).
- **Known differences:** after a change that ended where it began, Vim's `u` takes back that
  empty change; here it takes back the change before it (one `u` fewer). `<C-r>` right after
  such a change can redo its first step (the steps are undone, not dropped, as gpui-base has
  no call to drop redo). Listed in `docs/alpha/vim-mode.md`.
- The simulator coalesces typing only where gpui-base does (adjacent typing), so the tests see
  the undo steps the app has (amends ADR 1323's simulator).
