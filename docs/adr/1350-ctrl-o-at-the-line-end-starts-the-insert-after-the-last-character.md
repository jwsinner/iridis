# 1350 — After `<C-o>`'s command at a line's end the insert starts after the last character, and a put leaves the caret after its text

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (review of batch AE, finding 1) · **Related:** ADRs 1136, 1191, 1320, 1322

## Context
After `<C-o>`'s command the insert starts again where the command left the caret (ADR 1322).
A normal-mode caret never rests past a line's last character, so a command that ends at the
line's end (`D`, `dw`, `x` on the last character, `$`) left it on the last character, and the
insert started before that character. A put left the caret on the last character it put in.
From the end of a line `<C-o>` also kept the caret past the last character for the command,
where Vim puts it on the last one (ADR 1322's known difference).

On main (`vim::tests::hah::a_ctrl_o_command_that_ends_at_the_line_end_starts_the_insert_after_it`,
100 of 132 runs: 33 cases × native and engine typing × LF and CRLF):

- `wxyz`, `ia<C-o>Db<Esc>` gave `ba` (Vim: `ab`); `Ra<C-o>Db<Esc>` gave `b`: the `b` replaced
  the `a` typed before;
- `abc def`, `yiwwi<C-o>pX` gave `abc dabXcef` (Vim: `abc dabcXef`); `wR<C-o>pX` gave
  `abc dabXef`, the `c` put in replaced;
- `A<C-o>hX` on `wxyz` gave `wxyXz` (Vim: `wxXyz`); `A<C-o>lX` gave `wxyXz` (Vim: `wxyzX`).

The oracle of Vim's results for 110 `<C-o>` command lists (`ctrl_o_commands_match_vim`, run in
the four ways) failed 204 of 440 runs on main, findings 1 and 2 together.

## Research
- `:help i_CTRL-O`: "The CTRL-O command sometimes has a side effect: If the cursor was beyond
  the end of the line, it will be put on the last character in the line."
- Vim 9.1 as a program under tmux (`vim -u NONE -N`), black box: after `D`, `dw`, `x` and `~`
  on the last character, `$`, and `j`/`k` to a line shorter than the column, the insert
  starts after the last character; after `l` onto the last character, `e` and `h`, before
  the character the caret is on. From past the end, the caret is on the last character for
  the command, `j`/`k` keep the column the insert had (`A<C-o>j` from `ab` onto `cdef` puts
  the text before `e`), and when the command leaves the caret on the last character of that
  same line (`l`, `r-`, `X`, `:<CR>`, `k` on the first line, `P`), the insert starts after it.
  A charwise put leaves the caret after the text, as `gp`/`gP` do (`i<C-o>2pX`,
  `A<C-o>PX`); a linewise put on the first non-blank, as before. No Vim code was read.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Note where the command's own caret went past the end (the delete, `~`, `$`, `j`/`k` sites, only while `<C-o>` runs), and the line the caret was past the end of; the restart goes to the line's end when either applies and the caret is the engine's own; a charwise put after `<C-o>` is `gp`** | a flag per command; the line's end at the restart | Vim's rule in four places, read at one | the insert caret where Vim's is | a command that clamps elsewhere and is not listed starts before the last character, as on main |
| B. Let every normal-mode command keep a caret past the end while `<C-o>` runs | — | every clamp site changes; normal mode's invariant breaks for one command | — | commands written for a caret on a character meet one past it |
| C. Start after the last character whenever the caret ends on it | none | one test | — | wrong for `l` onto the last character and `e` (Vim starts before it) |

## Decision
**A.** `Vim::ctrl_o_end` (`CtrlOEnd`: `past`, `from_line`) is reset at `<C-o>`, which also
moves a caret past the end onto the last character and keeps its column in `curswant`; the
charwise delete, `~`, and the normal-mode `$`/`j`/`k` set `past`; `resume_insert` hands it to
the session, and `Vim::adopt` starts the insert at the line's end when `past` is set, or when
the caret is on the last character of `from_line`, and the caret is the one the engine put
there (an undo's is the editor's). `put` after `<C-o>` leaves the caret after a charwise text.

## Consequences
- **Tests:** the test above (33 cases), the oracle (110 cases, Vim's texts and carets), and the
  random-keys test's new keys (`iq<C-o>D`, `aq<C-o>dw`, `i<C-o>x`, `A<C-o>$`, `iq<C-o>p`,
  `Aq<C-o>P`, `R<C-o>p`, `A<C-o>h`, `A<C-o>j`, `i<C-o>~`); journey `vim-mode`, step "`<C-o>` at
  the line's end, `<C-o>:` and `<C-o>o`" (`0iq<C-o>Dz` gives `qz`).
- ADR 1322's known difference ("from the end of a line `<C-o>` keeps the caret past the last
  character") is withdrawn, and so is its line in `docs/alpha/vim-mode.md`.
