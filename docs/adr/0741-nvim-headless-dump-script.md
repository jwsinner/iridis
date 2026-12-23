# 0741 — Reading Neovim: one Lua script run by `nvim --headless` before and after the config, writing JSON

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0740, 0742, 0743

## Context
The ticket asks for `nvim_get_keymap` per mode, buffer-local maps where they matter, the
leader and the local leader, and a list of options, on Neovim 0.9-0.11. LazyVim loads most
of its keys lazily (`VeryLazy`, lazy.nvim key stubs), and LSP and gitsigns keys exist only
in a buffer once a server or gitsigns attaches.

## Research
Measured on Neovim 0.9.5, 0.11.7 and 0.13.0 (official Linux archives) with the three
fixture configs:
- `--cmd` runs before the user's config and `-c` after it, so the script can take a
  baseline of Neovim's own maps first and read the config's maps afterwards.
- Headless Neovim never sends `UIEnter`, and lazy.nvim waits for it before `VeryLazy`. The
  script fires `UIEnter`, waits 150 ms, then fires `User VeryLazy` if lazy.nvim has not.
- LSP keys: firing `LspAttach` on a scratch buffer with `data.client_id = -1` makes
  kickstart's and LazyVim's handlers set their maps. LazyVim's own LSP keys live in
  nvim-lspconfig's `opts.servers['*'].keys`, which the script reads through
  `lazy.core.plugin.values` and `LazyVim.lsp.keymaps`.
- gitsigns keys: calling `require("gitsigns.config").config.on_attach(buf)` sets them.
- `vim.json.encode` writes an empty table as `[]`; the reader takes `[]` or `{}` for maps
  and lists.
- `getscriptinfo({sid = n})` exists from 0.10 on; on 0.9 the script uses `:scriptnames`.
  Maps come back with the leader already substituted (`" ff"`), and `v` means visual and
  select.
- A LazyVim run takes 0.3-0.5 s with 401 maps, kickstart 0.6-1.3 s, init.vim about
  0.2 s.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. `:redir` + `:verbose map` text | one run | parsing Vim's listing (columns, `*`, `&`, "Last set from") is fragile and differs between versions | no descriptions or callbacks | loses Lua callbacks entirely |
| B. `nvim --embed` over msgpack-RPC | one run | needs an RPC client (msgpack) in Rust; plugins that wait for a UI still need events | same | a new dependency |
| C. `--headless` with a Lua script (`--cmd` before, `-c` after) that writes JSON | one run, under a second | the script is plain Lua, versioned with the crate (`src/dump.lua`) | descriptions, callback sources and excerpts | depends on `vim.json` (0.7+) |

## Decision
C. `nvim --headless -n -i NONE --cmd "lua dofile(vim.env.IRIDIS_NVIM_SCRIPT).pre()" -c "lua dofile(vim.env.IRIDIS_NVIM_SCRIPT).post()"`,
with the working folder in a fresh temporary folder (so `.nvim.lua` and exrc files of a
project do not run). `-n` turns swap files off and `-i NONE` turns ShaDa off.

The script records, for every global map plus the LSP and gitsigns buffer maps:
- mode, lhs, rhs, desc, noremap, expr and scope;
- whether it equals the baseline;
- for a Lua callback, its source and line, up to 8 lines of its body (600 characters) and up
  to 6 string upvalues;
- the defining script and line.

It also records lazy.nvim key specs (resolved by lazy's own `Keys.resolve`) and LazyVim's
LSP keys, the leader and local leader, the options, the plugin manager and plugin count, the
last 20 messages, and the stdpath folders (for redaction). It writes the result atomically
(`.tmp` and rename) to `$IRIDIS_NVIM_OUT`, then runs `qa!`.

## Reasoning
1. Performance: one short process, never longer than 10 s (ADR 0742).
2. Developer experience: the JSON is the fixture format too (ADR 0748), so the code that
   reads a user's Neovim is the code the tests exercise.
3. UI polish: descriptions and callback excerpts let the translator name the action and the
   report say where each mapping came from (`LazyVim`, `snacks.nvim`, `init.lua:186`).

## Consequences
- The script must stay compatible with Neovim 0.9 and later. Version-specific calls are
  wrapped in `pcall`.
- A plugin that defines its keys later than VeryLazy plus 50 ms is missed. The report then
  shows what came over, and the static reader is offered as well.

## How to overrule
Switch to msgpack-RPC (`--embed`) with the same JSON model. The translator does not change.
