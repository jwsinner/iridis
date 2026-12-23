# 0782 — Neovim import: tab commands, toggles and window keys land on the new actions; LazyVim coverage 86 of 162

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0744, 0750, 0779, 0780

## Context
B-08's acceptance: re-bless V-02's LazyVim coverage golden and raise its count. It was 71
of 162 (43.8 %).

## Decision
- Table rules: `Snacks.bufdelete.other`, `:BufferLineCloseOthers`, `:BufOnly`, `:tabonly`
  → `CloseOtherTabs`; `:BufferLineCloseLeft/Right` → `CloseTabsToLeft/Right`;
  `:BufferLineTogglePin` → `PinTab`; `:BufferLineGroupClose ungrouped` → ≈
  `CloseOtherTabs`; `:tabfirst`/`:tablast` → `FirstTab`/`LastTab`.
- Toggles, by description before snacks.toggle's catch-all: line numbers, wrap, indent
  guides, whitespace (`set list!`); "Toggle Diagnostics" → ≈ `ToggleInlineDiagnostics`;
  relative numbers name their own miss.
- Mappings whose keys are one window command (`<C-w>v`, `s`, `S`, `h/j/k/l`, `c`, `q`, `o`,
  `=`, after `<C-w><C-h>` → `<C-w>h`) become the group actions in normal mode
  (`table::WINDOW`), so `<leader>|`, `<leader>-`, `<C-h>`… land on actions and work without
  Vim mode's window keys.

Result: **86 of 162 (53.1 %)** on an action (60 exact, 26 ≈), 3 as keys, 73 skipped, each
naming what Iridis lacks. kickstart and the init.vim fixture move their `<C-w>` maps from
keys to actions too.
