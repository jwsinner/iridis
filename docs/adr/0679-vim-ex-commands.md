# 0679 — Ex commands: a small command line that maps file and tab commands to the IDE

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0670, 0682

## Context
V-01 lists `:w :q :wq :x :e <file> :<line> :noh :vsp/:sp` (once splits exist) and a small
`:` command line with completion. Tabs are Iridis's buffers.

## Decision
1. `vim/ex.rs` parses ranges (`N . $ % 'a '< '> +N -N a,b`) and the commands above;
   `vim/cmdline.rs` runs the command line (editing keys, `<C-r>`, history, Tab completion of
   command names, `:e` paths relative to the project, and `:set` options).
2. File and tab commands are `Effect::Ex(..)` for the adapter: `:w` → Save, `:q` → close
   the tab (prompts if dirty), `:q!` → close without saving, `:wq`/`:x` → save then close,
   `:wa`, `:qa` → Quit, `:e file` → open, `:e!` → reload, `:bn`/`:bp` → next/previous tab.
3. `:sp`/`:vsp` (and `<C-w>`) are `ExEffect::Split`/`ExEffect::Window` requests; until
   B-07's editor groups the adapter says there are no splits (ADR 0685).

## Alternatives considered
- **Route every Ex command to an IDE action.** Rejected for text commands (`:s`, `:d`,
  `:m`), which are engine edits with ranges.

## Consequences
- `:q` on the last tab closes the tab, not the window (`:qa` quits).
