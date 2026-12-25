# 1422 — A `<C-o>` command that stays in its tab is over when it has run; only one that opens another tab keeps the insert across a switch (amends 1395)

**Status:** accepted
**Date:** 2026-12-25 · **Decided by:** implementing agent for hardening batch AO, under spec §13.0 · **Tickets:** hardening AO (review of batch AL, finding 2) · **Related:** ADRs 1395 (amended), 1351, 1353

## Context
ADR 1395 keeps an insert going when `<C-o>`'s command opens another tab: a flag set when
`<C-o>`'s command sent an IDE command or action, cleared at the next key. Any command of
that kind set it, also `:w`, `:s` and a Go to Definition into the same file, so a tab
switch long after (a click on another tab, a panel's jump) started Insert mode there. On
main (`vim::tests::hao::a_later_tab_switch_after_a_ctrl_o_command_that_stayed_is_normal_mode`):
after `ia<C-o>:w<CR>`, a click on another tab, then `x`, the `x` was typed into it
(`x¦xyz` in Insert mode, where Vim's `x` deletes: `¦yz`).

## Research
- `:help i_CTRL-O`: one command, then back to insert mode in the same buffer. Iridis's own
  rule (ADR 1395's tests): a tab switch in insert mode starts the other tab in normal mode;
  only `<C-o>`'s command that opens the tab carries the insert there.
- gpui-base 1.0's Go to Definition: the answer is dropped if the caret or text changed, or
  the editor lost focus, before it came; the editor's blur cancels the request. A switch the
  IDE makes for `:e` or a definition in another file happens after the update that ran the
  key (`window.dispatch_action` defers; `Editors::open` is async for a file not yet open).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Clear the flag after a time | a timer | a race against the file open | right most of the time | a slow open loses the insert |
| **B. The flag lasts only to the end of the update that ran the key (`Vim::run_over`), unless the command waits for a tab to open: `:e`/`:split` of a file, or `gd` (`CtrlOAwait`); then it lasts until the user's next key or click, or for `gd` until its answer lands in the same tab** | a flag test at the end of an update | one rule, the same in the simulator | the badge is right after any switch | — |
| C. Keep it; list a difference | — | — | text typed as commands or commands as text after a switch | — |

## Decision
**B.** `ctrl_o_done` records what the command waits for. The adapter calls `run_over` when
the update's effects are sent (`vim_update_over`, after deferred actions), and
`vim_ctrl_o_wait_over` at a keystroke and a mouse-down. For `gd` it keeps the tab, the
caret and the text from when it asked: a caret move in that tab, with the text unchanged,
is the answer landing in the same file, and ends the wait.

## Consequences
- **Tests:** the test above (`:w` then a click on a tab or an IDE switch, from Insert and
  Replace mode, `:s`, `gd` landing in the same file, `gd` then a click; and ADR 1395's `:e`
  and `gd` into another tab still inserting there), native and engine typing; the
  random-keys test types `ia<C-o>:w<CR>`.
- **Founder step:** on macOS and Windows, `<C-o>:w` in insert mode, then a click on another
  tab: normal mode there ("Vim Ctrl-o (hardening AO)" in the demo READMEs).
