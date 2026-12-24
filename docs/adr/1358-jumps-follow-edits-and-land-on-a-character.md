# 1358 — The jump list's places follow edits as marks do, and a jump always lands on a character

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (found by the random-keys test) · **Related:** ADRs 1136, 1191

## Context
Marks inside an edited span move to its start; the jump list's places inside it kept their
byte offset, and normal-mode `<C-o>` used it with no snap to a character. `Text::snap`, given
an offset inside a character, looked for the cluster from there and could return it. The
random-keys test found it (seed 16, text 4: a caret at byte 3 of `a👍🏽x👍🏽`). On main
(`vim::tests::hah::a_jump_back_never_lands_inside_a_character` failed on its first case): on
`abc¦defgh`, `G`, an IDE edit replacing `abcdefgh` with `a👍🏽x👍🏽`, then `<C-o>`, handed the
editor caret 3, inside 👍. (A jump at byte 1 of `👍`, and the engine's own `cw` over a
jump's place, came out right on main; the test keeps them.)

## Research
- `:help jumplist`, `:help CTRL-O`: back to an older position. Vim keeps marks and jumps by
  line and column and adjusts both on edits (`:help mark-motions`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Jumps inside an edited span go to its start (as marks); a jump snaps to a cluster and clamps to normal mode's caret when used; `Text::snap` floors to a char boundary first** | a compare per jump per edit (the list holds at most 100) | marks and jumps behave alike | — | — |
| B. Only snap when used | — | — | the jump lands somewhere in the replaced text | — |

## Decision
**A.**

## Consequences
- **Tests:** the test above (an IDE edit and the engine's own change, native and engine
  typing); the random-keys test's invariant that every caret is on a character.
