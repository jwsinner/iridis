# 0780 — Vim: a window is an editor group; `:sp`/`:vsp` and `<C-w>` keys drive the groups

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0685, 0776

## Context
V-01 emits `ExEffect::Split { vertical, path }` and `ExEffect::Window(c)`; until B-08 the
adapter showed "No split editors yet" and mapped window moves to tabs (ADR 0685).

## Decision
- `:vsp [file]`, `:vs`, `:vnew` and `<C-w>v` split right; `:sp [file]`, `:new`, `<C-w>s`,
  `<C-w>S` and `<C-w>n` split down. With a file, the new group shows it (opening it if it
  is not open).
- `<C-w>h/j/k/l` focus by direction (nothing when there is no group there, as in Vim);
  `<C-w>w`/`W` next/previous group, wrapping; `<C-w>p` the previous group; `<C-w>t`/`b`
  the first/last.
- `<C-w>q`/`c` and `:q` close the group's tab (only this view when the file is open in
  another group); a group closes with its last tab, so with one tab per group this is
  Vim's window close. `:q!` closes without asking. `<C-w>o` closes the other groups.
  `<C-w>=` (new in the engine) evens out the sizes.

## Alternatives considered
`<C-w>q` closing the whole group with all its tabs was rejected: a group can hold many
files, and closing them all from a two-key chord is destructive. VSCodeVim makes the same
choice (MIT; idea only, no code).
