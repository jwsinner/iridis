# 1351 — `<C-o>:` and `<C-o>/` come back to insert or Replace mode when the command line runs or is left

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (review of batch AE, finding 2) · **Related:** ADRs 1320, 1322

## Context
The engine went back to insert mode after `<C-o>`'s command only after a key in normal or
visual mode. A `:` command or a search ends in command-line mode, so after Enter or Esc it
stayed in normal mode while the badge said `(INSERT)`, and the next key ran as a command.
On main (`vim::tests::hah::ctrl_o_then_a_command_line_returns_to_insert_mode`, 40 of 40
runs): `ia<C-o>:s/d/Q/<CR>x<Esc>` on `abc def` gave `abc Qef` (`x` deleted; Vim:
`xaabc Qef`); `<C-o>/def<CR>x` deleted the `d`; `<C-o>:w<CR>x` deleted too.

## Research
- `:help i_CTRL-O`: "execute one command, return to Insert mode". A command line is one
  command.
- Vim 9.1 (tmux, black box): `ia<C-o>:s/d/Q/<CR>x<Esc>` → `xaabc Qef`; `ia<C-o>/def<CR>x<Esc>` →
  `aabc xdef`; `<C-o>:<Esc>x` and `<C-o>/de<Esc>x` put `x` in where the caret was; from Replace
  mode the `x` replaces; `.` after the search's insert puts `x` in, as `i`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The same check after a command-line key: back in normal mode with nothing pending, the insert starts again** | a flag test per command-line key | one helper (`ctrl_o_done`) for both modes | the badge is right | — |
| B. Leave `<C-o>:` in normal mode and fix the badge | — | — | the user's next text runs as commands | loses typed text to commands |

## Decision
**A**: `Vim::ctrl_o_done` runs after normal, visual and command-line keys.

## Consequences
- **Tests:** the test above (10 cases, with `:w` still going to the IDE), the oracle's `:`,
  `:s` and `/` cases, the random-keys test's `ia<C-o>:s/a/Q/<CR>x<Esc>`, `ia<C-o>/b<CR>x<Esc>`,
  `i<C-o>:<Esc>`, `R<C-o>/x<Esc>`; the journey step's `A<C-o>:s/z/Z/<CR>w`.
