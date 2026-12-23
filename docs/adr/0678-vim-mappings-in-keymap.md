# 0678 — Vim mappings live in keymap.txt in Vim notation; LazyVim-style leader defaults map to Iridis actions

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0454, 0673, 0681

## Context
V-01: user mappings in keymap.txt, in Vim notation, the right-hand side being keys
(recursive or not) or an Iridis action by name; this is the format V-02 imports into.
`<leader>` bindings follow LazyVim with Space as leader.

## Decision
1. **keymap.txt** keeps its GPUI lines; a line whose first word is a map command (`map`,
   `nmap`, `vmap`, `xmap`, `omap`, `imap`, `cmap`, `map!`, the `noremap` forms and their
   abbreviations, the `unmap` forms) or `let` is a Vim line. `keymap::parse` skips them and
   `keymap::vim_lines` collects them; Vim mode applies them when it turns on.
2. **RHS**: one word naming an action (`QuickOpen`, a full `ns::Name`, or IdeaVim's
   `<Action>(Name)`) runs the action; anything else is keys in Vim notation.
3. **Modifiers** `<silent> <buffer> <nowait> <unique>` are accepted and ignored; `<expr>`
   is refused (no Vim script).
4. **Defaults** (`mapping::defaults`): `gd` GoToDefinition, `gr` FindReferences, `K`
   ShowHover, `[d`/`]d` Previous/NextDiagnostic, `]h`/`[h` changes, `gt`/`gT` tabs,
   `<leader><Space>`/`<leader>ff` files, `<leader>/`/`<leader>sg` search, `<leader>e`
   explorer, `<leader>ca` code actions, `<leader>cr` rename, `<leader>cf` format,
   `<leader>bd` close tab, `<leader>gg` changes, `<leader>t…` tests, `<leader>d…` debugger;
   user lines win. (`gc` is the comment operator in the engine, not a mapping.)
5. **Timeout**: a prefix waits `timeoutlen` (300 ms), then runs as keys.

## Alternatives considered
- **A separate vimrc-like file.** Rejected: the ticket names keymap.txt, and one file is
  easier to explain.
- **GPUI notation for Vim mappings.** Rejected: V-02 imports from `init.lua`/`.vimrc`.

## Consequences
- A bad Vim line is logged and skipped; the others apply.
- Changing keymap.txt applies when Vim mode is next turned on or at the next launch.
