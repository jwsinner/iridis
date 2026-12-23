# 0747 — Without Neovim: a tolerant Lua tokenizer and a Vim-script line reader, following requires, never failing

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0740, 0742, 0744

## Context
The ticket's static fallback reads a pasted or opened init.lua/init.vim. It must find
`vim.keymap.set`, `map`, `nnoremap`, `vim.g.mapleader`, `vim.opt.*`/`set` and LazyVim
`keys = {…}`, and be robust to anything it cannot parse. With no Neovim installed, the
kickstart `vim.keymap.set` lines must still import.

## Research
- kickstart defines helpers such as `local map = function(keys, func, desc, mode) …
  vim.keymap.set(mode, keys, func, { buffer = …, desc = 'LSP: ' .. desc }) end`. LazyVim
  configs call `LazyVim.safe_keymap_set`. Both must be read through the helper's signature.
- Lua parsers in Rust (full_moon, MPL-2.0) are large, and their licences need review. A
  token-level reader is enough for literal calls and tables.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Regexes over lines | fast | breaks on multi-line calls and tables | misses | false matches inside strings and comments |
| B. A full Lua parser crate | fine | a large dependency for a fallback | same | fails the whole file on syntax it does not know |
| C. A small tokenizer (names, strings with long brackets, numbers, punctuation; comments dropped) and a scanner for the call shapes, with helper-signature inference | about 1 ms for kickstart | about 1300 lines with tests | same | anything computed at runtime is not seen (counted in the notes) |

## Decision
C. `statics.rs`.

The Lua side reads:
- `vim.keymap.set`, `vim.api.nvim_set_keymap` and `LazyVim.safe_keymap_set`;
- local aliases (`local map = vim.keymap.set`) and helper functions whose body calls one of
  them (parameters mapped to mode, lhs, rhs and desc; `mode = mode or 'n'`; a desc prefix;
  `buffer`);
- `require` aliases, so that `builtin.find_files` is known as `telescope.builtin.find_files`;
- `vim.g.mapleader`/`maplocalleader`, and `vim.o`/`opt`/`go`/`wo`/`bo` assignments with
  literal values, including `vim.opt.x:append` and values inside `vim.schedule(function() …
  end)`;
- `vim.cmd [[ … ]]` blocks as Vim script;
- lazy.nvim specs' `keys = { … }`, converted to mappings with the final leader;
- `import =` folders under `lua/`.

The Vim-script side reads `let mapleader`/`maplocalleader`, `set` items, and every map
command with `<silent>`/`<expr>`/`<buffer>`.

`read_file` follows `require`s and imports inside the config's `lua/` folder, up to 200
files and 4 MiB. `read_text` (paste) notes the files it could not follow. Calls it could not
read (a computed lhs, a loop) are counted in a note. The reader never panics; a test feeds it
truncated and binary input.

## Reasoning
1. Performance: milliseconds, off the UI thread.
2. Developer experience: no new dependency. The kickstart and init.vim goldens cover it
   (`static.report.golden`).
3. UI polish: the report says it was read without Neovim and which kinds of mappings need
   Neovim.

## Consequences
On kickstart, the static read gives 26 actions, 4 keys and 19 skipped. That is every
literal `vim.keymap.set` in the file, plus the helper's LSP maps. The live run gives the
same 26 actions plus plugin-made keys.

## How to overrule
Swap in a Lua parser crate behind `statics::read_text`; the `Read` result does not change.
