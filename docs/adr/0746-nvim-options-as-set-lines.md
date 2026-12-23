# 0746 — Options come over as `set` lines in keymap.txt, read by Vim mode with `:set`'s own code

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0673 (option defaults), 0678, 0743, 0745

## Context
The ticket asks for number, relativenumber, tabstop, shiftwidth, expandtab, scrolloff,
clipboard, ignorecase, smartcase, wrap and cursorline, "plus others V-01 supports". V-01's
options (ignorecase, smartcase, hlsearch, incsearch, wrapscan, shiftwidth 1-16, clipboard,
timeoutlen) last only for the session (`:set`). No file keeps them.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. New `vim.*` keys in settings.txt | one more parse | two files for one import | same | two places to look |
| B. `set` lines in keymap.txt, parsed as a V-01 Vim line and applied with `:set`'s parser | none | one file, Vim's own syntax | the import block shows them | `set` becomes a reserved first word in keymap.txt (it was never a valid GPUI key) |

## Decision
B.
- `mapping::Line::Set(items)`, and `is_vim_line` takes `set`.
- `engine::Options::set(item)` is `:set`'s parser, moved out of `cmdline.rs` so that both
  share it; `apply_keymap` runs it for each item.
- The import writes `set` lines only for options V-01 has and only when they differ from
  Iridis's default, for example `set shiftwidth=4` with the note "for >> and <<; mix format
  still indents Elixir by 2".
- number, relativenumber, wrap, expandtab, cursorline, tabstop and scrolloff are shown in
  the report with what Iridis does instead (always shows line numbers, no relative numbers
  yet, never wraps lines, ADR 0150). They are never written.

## Reasoning
1. Performance: a few string compares when Vim mode turns on.
2. Developer experience: there is one place for Vim configuration, and the same syntax as in
   Neovim.
3. UI polish: the user sees why `relativenumber` did not come over.

## Consequences
- `reload_vim_keymap` resets the options to the defaults before applying keymap.txt again,
  so a removed `set` line is undone.
- Missing targets, proposed as follow-up tickets: relative line numbers, scroll margin
  (scrolloff), soft wrap.

## How to overrule
Move the options to settings.txt (`vim.shiftwidth` …) and have `report::block` leave the
`set` lines out.
