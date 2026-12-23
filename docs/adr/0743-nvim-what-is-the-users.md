# 0743 — Only the user's own mappings and options: hide Neovim's defaults, plugin plumbing, group labels and other modes

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0741, 0744, 0749

## Context
`nvim_get_keymap` returns everything: Neovim's own defaults (`Y`, `<C-L>`, `gc`, `grn`,
`[d`, matchit, netrw), `<Plug>` plumbing, which-key's group labels (`+git`) and select or
terminal mode maps. LazyVim reports 401 maps, and the user wrote few of them. A running
Neovim also reports every option, not only those the config set.

## Research
Counts for the three fixtures (Neovim 0.13.0):

| Config | Neovim defaults | `<Plug>`/`<SNR>` | which-key groups | select/terminal only |
|---|---|---|---|---|
| LazyVim | 66 | 17 | 1 | 6 |
| kickstart | 82 | 35 | 0 | 1 |
| init.vim | 80 | 17 | 0 | 0 |

kickstart does not set `shiftwidth`. Neovim's default of 8 would otherwise have been written
as `set shiftwidth=8`, which is wrong for Elixir.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Show everything | none | the user reads 400 rows | noisy | imports defaults that differ from Vim mode's on purpose |
| B. Hide maps that match a baseline taken before the config (`--cmd`), maps from `$VIMRUNTIME`, `<Plug>`/`<SNR>` maps, which-key groups and select/terminal-only maps, and options at Neovim's default; count each | none | a short report | the report says what was left out, in one line | a user who remapped a default to itself is hidden (harmless) |

## Decision
B. A map is hidden when any of these holds:
- its rhs and callback match the `--cmd` baseline (ADR 0741);
- it comes from `$VIMRUNTIME` (matchit, netrw, zip);
- its lhs starts with `<Plug>` or `<SNR>`;
- it is a which-key group label (no rhs, no callback, desc starting with `+`);
- it exists only in select or terminal mode, which Vim mode does not have.

An option is hidden when it equals Neovim's default from a fixed table:
- ignorecase, smartcase and expandtab off;
- hlsearch, incsearch, wrapscan and wrap on;
- shiftwidth and tabstop 8;
- clipboard "";
- timeoutlen 1000;
- number, relativenumber and cursorline off;
- scrolloff 0.

These have been stable since 0.5 and `:h vim-differences` lists them. The static reader only
sees options the config sets, so nothing is hidden there.

Each hidden kind is counted on the report's "Left out" line. A mapping that exists in
several modes with the same result is one row (`nxo`).

## Reasoning
1. Performance: none to speak of.
2. Developer experience: the report lists what the user configured, so each row is worth
   reading.
3. UI polish: LazyVim's report has about 270 rows, not 400. Skipped rows are collapsed
   behind a "Show the N skipped" button (ADR 0749).

## Consequences
Neovim's defaults that differ from Vim's are not imported. For example `Y` is `y$` in
Neovim, but Vim mode already does that (ADR 0673).

## How to overrule
Change the filters in `translate::entry` and `option_rows`. The goldens show the difference.
