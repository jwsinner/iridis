# 1353 — A `<C-o>` command that starts an insert of its own ends with its Esc

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (review of batch AE, finding 4) · **Related:** ADRs 1322, 1351

## Context
`return_to_insert`, the flag that sends the engine back after `<C-o>`'s command, was left set
when the command (`o`, `A`, `cw`, `R`, `vc`) started its own insert. After that insert's Esc
the badge said `(INSERT)` in normal mode, also after a later `ix<Esc>`, and `Vim::wants` took
Esc from the IDE (its popups did not close on it). On main
(`vim::tests::hah::a_ctrl_o_command_that_starts_its_own_insert_ends_with_its_esc`) the texts
were Vim's, and the badge read `(INSERT)` in normal mode for every key list.

## Research
- `:help i_CTRL-O`: "If you then use a command [to] enter Insert mode again it normally
  doesn't nest. Thus when typing `a<C-O>a` and then <Esc> takes you back to Normal mode, you
  do not need to type <Esc> twice."
- Vim 9.1 (tmux): `ia<C-o>o x<Esc>`, `ia<C-o>Ax<Esc>`, `ia<C-o>cwx<Esc>`, `ia<C-o>Rxy<Esc>`,
  `ia<C-o>vcx<Esc>` end in normal mode with the texts the test expects.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Clear the flag when the command enters insert or Replace mode, and in `end_insert`** | none | the flag means what it says | the badge is right | — |
| B. Clear it only in `finish_insert` | none | — | the badge shows `(INSERT)` during the command's own insert | — |

## Decision
**A** (`Vim::ctrl_o_done`, `Vim::end_insert`).

## Consequences
- **Tests:** the test above (6 key lists × native and engine typing, the badge and `wants(Esc)`
  checked); the random-keys test checks after every key that `(INSERT)` shows only with an
  insert to go back to, and types `ia<C-o>oz<Esc>`, `i<C-o>Az<Esc>`, `Ra<C-o>cwz<Esc>`; the
  journey step ends `A<C-o>o x<Esc>` and waits for `NORMAL`.
