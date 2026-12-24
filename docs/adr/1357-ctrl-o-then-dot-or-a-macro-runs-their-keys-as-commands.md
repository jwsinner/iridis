# 1357 — `<C-o>` then `.` or a macro runs their keys as commands

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (found while fixing finding 4) · **Related:** ADRs 1290, 1322, 1353

## Context
`.` and `@a` queue their keys and return. After `<C-o>` the engine took the queued keys'
start for the command's end and went back to insert mode, so the keys were typed into the
file. On main (`vim::tests::hah::ctrl_o_then_dot_or_a_macro_runs_their_keys_as_commands`, 20
of 20 runs): `qaxqia<C-o>@ab<Esc>` on `abcd` put in `x` (Vim: deletes a character), and
`xi<C-o>.` typed `x`.

## Research
- `:help i_CTRL-O`: execute one command. `.` and `@a` are one command each.
- Vim 9.1 (tmux): `qaxqia<C-o>@ab<Esc>` → `abcd` loses a character; `qalqi<C-o>2@aX<Esc>` puts
  `X` two characters on; `cwq<Esc>wi<C-o>.r<Esc>` replaces the word, and the `.`'s own insert
  ends with its Esc (`r<Esc>` is then a cancelled `r`); after `qalqi<C-o>@a` the mode is
  insert. Vim's `<C-o>.` inside an insert repeats the change before the insert; here `.`
  repeats the text typed before `<C-o>` (ADR 1322's `.` record): a known difference.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Queue an end marker key after the keys of `.` or a macro run from `<C-o>`; the return to insert waits for it** | one key per run | one marker, handled in `key` | — | the marker must never reach a recording or the editor (it is marked as already recorded and is handled before any mode) |
| B. Run the keys at once, inside the `.` or `@` command | — | the queue's order with mappings and nested macros breaks | — | macro limits (ADR 1290) need the queue |

## Decision
**A** (`CTRL_O_END`, `Vim::queue_ctrl_o_end`).

## Consequences
- **Tests:** the test above (5 cases); the random-keys test's `i<C-o>.`, `i<C-o>@a`.
- **Known difference:** `<C-o>.` repeats the text typed before `<C-o>` (Vim: the change
  before the insert). Listed in `docs/alpha/vim-mode.md`.
