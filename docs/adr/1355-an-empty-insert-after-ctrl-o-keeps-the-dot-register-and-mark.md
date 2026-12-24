# 1355 — An insert that starts again after `<C-o>` or an arrow key and types nothing keeps `".` and `'.`; `'.` is the last character put in

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (review of batch AE, finding 6) · **Related:** ADRs 1191, 1322

## Context
Each segment of an insert split by `<C-o>` or an arrow key (ADR 1322) set the `".` register
and the `'.` mark at its end, also when nothing was typed in it. On main
(`vim::tests::hah::an_empty_insert_after_ctrl_o_keeps_the_dot_register_and_mark`, 28 of 40
runs): `iX<C-o>3l<Esc>".p` on `abcdef` put in nothing (Vim: `X`), and `` `. `` went to where
the insert stopped. `'.` was also one past the last character put in (Vim: on it).

## Research
- `:help quote.`: "Contains the last inserted text". `:help '.`: "To the position where the
  last change was made."
- Vim 9.1 (tmux): after `iX<C-o>3l<Esc>`, `".` is `X` and `` `. `` is on the `X`; the same
  after `iX<Right><Right><Esc>`; `iXY<Esc>0`.` lands on `Y`; an insert that typed nothing at
  all (`i<Esc>`, or `A<C-o>0<Esc>` whose `A` part typed nothing) empties `".`; `'^` is where
  insert mode stopped in every case.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A segment after a split that typed nothing leaves `".` and `'.` alone; one that typed sets `'.` on its last character; `'^` always** | none | one flag (`split`) on the session | Vim's marks and register | — |
| B. Keep setting both at every segment's end | — | — | `".p` and `` `. `` lose the text typed before `<C-o>` | — |

## Decision
**A.**

## Consequences
- **Tests:** the test above (10 cases); the random-keys test's `iX<C-o>3l<Esc>".p`.
