# 1395 — A `<C-o>` command that opens another tab goes on inserting there; a mapped IDE action ends `<C-o>`

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AL, under spec §13.0 · **Tickets:** hardening AL (review of batch AH, finding 7) · **Related:** ADRs 1351, 1353

## Context
`<C-o>:e file` or `<C-o>gd` (Go to Definition) opens another tab. The tab switch resets
the engine to normal mode there, so the text typed next ran as commands. On main
(`vim::tests::hal::ctrl_o_then_a_command_that_opens_another_tab_goes_on_inserting_there`):
after `ia<C-o>:e other<CR>` and the switch, `Z<Esc>` on `xyz\nwv` gave `¦xyz\nwv` (the
`Z` ran as a command), not `¦Zxyz\nwv`. While fixing it: `<C-o>gd`, a mapped IDE action,
never ran `<C-o>`'s end, so even in the same tab it stayed in normal mode under an
`(INSERT)` badge.

## Research
- `:help i_CTRL-O`.
- Vim 9.1 (tmux, `:set hidden`): after `ia<C-o>:e other<CR>Z<Esc>` the `Z` is typed in
  `other`, in insert mode (Replace mode after `Ra<C-o>:e`), `.` repeats it, and `'^` in
  the first buffer is where its insert stopped.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Keep the reset; list a difference | — | — | text typed as commands | — |
| **B. When `<C-o>`'s command came back to insert in a run that sent an IDE command or action, a tab switch before the next key keeps the insert: `reset` writes the old tab's `'^` and the new tab starts an insert (Insert or Replace) at its caret** | a flag test per reset | a flag set in `ctrl_o_done`, cleared at every key and at `passthrough` | the badge stays right | a language server that answers `gd` after the next key: the switch then resets as before |

## Decision
**B**, and a mapped action (`Rhs::Action`) runs `<C-o>`'s end as a command does. The insert
starts in the new tab when the adapter sees the switch (`vim_resume_after_switch`, a sync
with the new tab's text and caret), so the badge reads INSERT before a key is typed and Esc
there ends it; if a key comes first (the switch seen only at the key), the engine's next step
starts it.

## Consequences
- **Tests:** the test above, with and without native typing: `:e`, `R` then `:e`, `gd`
  opening a tab, the badge right after the switch, Esc right after it, `gd` staying in the tab (`a¦Zabc`), a tab switch in insert mode without
  `<C-o>` (normal mode there, as before), and `<C-o>:w<CR>` then a typed key then a switch
  (normal mode). The random-keys test types `i<C-o>gd`. The simulator's tab switch
  (`Sim::switch_to`) resets the engine as the adapter's `vim_switch` does.
- **Founder step:** `<C-o>:e` and `<C-o>gd` go on inserting in the new tab on macOS and
  Windows ("Vim Ctrl-o (hardening AL)" in the demo READMEs).
