# 1393 — `<C-o>`'s ends are counted, one frame per marker, so a long macro costs nothing more and a nested `<C-o>` is its own

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AL, under spec §13.0 · **Tickets:** hardening AL (review of batch AH, findings 4 and 6) · **Related:** ADRs 1228, 1290, 1353, 1357 (amended)

## Context
ADR 1357 queues an end marker (`CTRL_O_END`) after the keys of `.` or a macro run from
`<C-o>`, and the return to insert waits for it. Two defects:
- **Finding 4.** After every key the engine looked through the whole queue for a marker, so
  `<C-o>` then a counted macro took time quadratic in the keys queued. On main
  (`vim::tests::hal::ctrl_o_then_a_long_macro_takes_as_long_as_the_macro`, debug build, load
  about 11) `i<C-o>2000@a` of a 50-key macro took 54.8 s where `2000@a` took 0.31 s. In the
  app (journey `vim-mode`, step "<C-o> then a long macro, and . of R on a shorter line")
  `<C-o>20000@a` of `jk` took about 11 s.
- **Finding 6.** A `<C-o>` inside the macro took the outer macro's marker for its own end, so
  its command's insert waited for the whole macro, and the keys after it ran as commands. And
  after a macro whose keys started and ended an insert of their own, the outer insert did not
  start again. On main (`ctrl_o_then_a_macro_with_inserts_of_its_own_comes_back_to_the_insert`,
  14 failed): with `@a` = `ix<C-o>ly<Esc>`, `iQ<C-o>@aZ<Esc>` on `abcd` gave `QxaZbcd`
(Vim: `Qxa¦Zybcd`).

## Research
- `:help i_CTRL-O`, `:help @`: the macro is the one command; the insert comes back after it.
- Vim 9.1 (tmux): `iQ<C-o>@a` with `@a` = `ix<Esc>` is back in insert mode (in Replace mode
  after `RQ<C-o>@a`), at the caret the macro left; after `<C-o>.` of an insert it is not.
  A `<C-o>` inside the macro returns to the macro's own insert at its command's end.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Keep the scan, cache its result per run | linear per run, but each nested macro rescans | a cache to keep true | — | — |
| **B. A stack of frames, one per marker queued (`ctrl_o_frames`), and the depth at `<C-o>` (`ctrl_o_base`): `<C-o>`'s command has ended when no frame above its base is left** | one compare per key | the frames are pushed with the marker and popped when it runs; every queue clear clears them | — | a frame and its marker must stay paired: the random-keys test checks it after every key |

## Decision
**B.** A frame says whether `<C-o>` left Replace mode and whether its keys are a macro's. When
a macro's marker runs in normal mode with nothing pending, no insert and no `.` replaying,
the insert starts again at the caret in the mode `<C-o>` left (amends ADR 1357: after the
macro's own insert, too). An interrupt (Esc during a long run, a click, the step cap) marks
the frames not to start an insert.

## Consequences
- **Tests:** the two tests above (the first with the bound `plain × 4 + 2 s`; with the fix
  the hal tests run in about 0.7 s in all), 8 cases and a nested `@b` for the second; the
  random-keys test types `qaix<C-o>ly<Esc>q`, `iQ<C-o>@aZ<Esc>`, `RQ<C-o>2@a` and checks
  the frames against the markers queued after every key.
- **Journey:** `vim-mode` times `<C-o>20000@a` of `jk` beside `20000@a` alone (see the
  progress entry).
