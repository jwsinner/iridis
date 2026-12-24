# 1392 — A charwise put with a line break after `<C-o>` starts the insert at the text's start

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AL, under spec §13.0 · **Tickets:** hardening AL (review of batch AH, finding 3) · **Related:** ADR 1350 (amended)

## Context
ADR 1350 made a charwise put after `<C-o>` leave the insert after the text put in, as `gp`
does. That holds for text on one line; for text with a line break Vim's `p` and `P` leave
the caret at the text's start, and the insert starts there. On main
(`vim::tests::hal::a_multi_line_put_after_ctrl_o_starts_the_insert_before_it`, 32 of 40
runs) `vjy<C-o>pZ<Esc>` on `abc\ndef` gave `abcabc\nd¦Z\ndef`.

## Research
- `:help p`, `:help gp`, `:help i_CTRL-O`.
- Vim 9.1 (tmux): 30 key lists `vjyw{i,a,A,I,R}q<C-o>{p,P,gp,gP,2p,2P}X<Esc>`: after `p`,
  `P`, `2p` and `2P` of text with a line break the `X` goes at the text's start; after
  `gp` and `gP` after it. Added to the oracle `ctrl_o_commands_match_vim` (main: 32 of the
  new 120 runs failed).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. After `<C-o>`, only text on one line moves the caret past it** | — | one condition | — | — |
| B. Leave it; list a difference | — | — | text typed in the wrong place | — |

## Decision
**A.** `gp`/`gP` keep the caret after the text, as before.

## Consequences
- **Tests:** the test above (10 cases, `p`, `P`, `2p`, from `i`, `a`, `A`, `R`), the
  oracle's 30 new Vim results; the random-keys test types `vjy<C-o>pZ<Esc>` and
  `vjyi<C-o>P`.
