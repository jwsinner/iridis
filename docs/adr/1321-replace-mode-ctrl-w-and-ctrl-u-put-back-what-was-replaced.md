# 1321 — Replace mode's `<C-w>` and `<C-u>` put back what was replaced

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AE, under spec §13.0 · **Tickets:** hardening AE (found while fixing finding 1 of the review of batch AB) · **Related:** ADRs 1191, 1293, 1320

## Context
In Replace mode `<C-w>` and `<C-u>` deleted the text before the caret as in insert mode. The
characters the typed text had replaced were gone, and the session's stack kept their
entries, so a later Backspace wrote one of them over the user's text. On main
(`vim::tests::hae::ctrl_w_and_ctrl_u_in_replace_mode_put_back_what_was_replaced`, 28 of 28
runs): `xx ¦abcd ef`, `RXY<C-w>` gave `xx cd ef` (Vim: `xx abcd ef`), and a Backspace after
it gave `xxbcd ef`, the space overwritten by `b`.

## Research
- `:help Replace-mode`: "If you delete characters in Replace mode (with <BS>, CTRL-W, or
  CTRL-U), what happens is that you delete the changes. The characters that were replaced
  are restored."
- Vim 9.1 (`vim -u NONE`): `RXY<C-w>` on `xx abcd ef` at `a` gives `xx abcd ef`; `RX Y<C-w>`
  gives `xx X cd ef`; `RXY<C-u>` from `b` gives `xx abcd ef`. With an accent typed onto the
  `e` before `R`, Vim's `<C-w>` takes the `e` too.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `<C-w>`/`<C-u>` find where they stop as in insert mode, then take one Replace-mode Backspace at a time back to there, each against the text the ones before left** | one edit per cluster taken back (a word: a few) | one rule: the same stacks as Backspace | — | many small edits in one step; they collapse into the change's one undo step at Esc |
| B. One edit over the span, rebuilt from the stack | one edit | a second way of reading the stacks | — | the joined entries (ADR 1293) make the rebuilt text hard to get right |
| C. Leave them as in insert mode | — | — | — | the user's characters stay replaced; a later Backspace writes over text |

## Decision
**A**, in `vim/insert.rs`: `Vim::replace_back` is Replace mode's Backspace (the edit and the
caret after it), used by Backspace and, in a loop down to the stop, by `<C-w>` and `<C-u>`.
Before where the insert began they only move. An accent typed onto a cluster from before
`R` is taken back as Backspace takes it (ADR 1293), keeping that cluster.

## Consequences
- **Tests:** `vim::tests::hae::ctrl_w_and_ctrl_u_in_replace_mode_put_back_what_was_replaced`
  (7 cases, Vim 9.1's texts with Neovim's `backspace=indent,eol,start`; native and engine
  typing, LF and CRLF). The random-keys test types `<C-w>` and `<C-u>`, in Replace mode too.
