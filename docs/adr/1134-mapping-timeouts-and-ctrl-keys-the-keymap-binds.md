# 1134 — Every mapping prefix times out except the leader and the engine's own prefixes; Ctrl keys keymap.txt binds to IDE actions stay the IDE's

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-06, VIM-12, VIM-22, VIM-15 (im2) · **Related:** ADRs 0678, 0681

## Context
- **VIM-06.** Only insert and command-line mode used `timeoutlen` (ADR 0678). In normal,
  visual and operator-pending mode a key that starts a mapping waited for ever: with
  `vmap jk <Esc>`, a lone `j` in visual mode did nothing until another key came; with
  `nmap xx dd`, a lone `x` never deleted. `:help 'timeout'` says the keys run as the keys
  they are once `'timeoutlen'` has passed.
- **VIM-12.** ADR 0681 gives Vim a fixed set of Ctrl keys (`Ctrl-w`, `Ctrl-d`, …). A user who
  binds one of them to an IDE action in keymap.txt (`ctrl-w CloseTab`) got Vim's meaning
  in Vim mode anyway: their own binding never ran.
- **VIM-22.** Counts before mappings, `noremap` and held keys before a non-mapping key
  needed tests; one case was wrong (below and ADR 1136).

## Decision
1. **Timeouts in every mode.** `needs_timeout` is true for any held prefix, except:
   - the leader, which waits for the next key, as LazyVim's which-key does (ADR 0678);
   - the engine's own prefixes `g z [ ] Z`. In Vim, after a mapping's timeout passes, `g`
     is the built-in `g`, which waits without a timeout, so a slow `gd` or `]d` still works.
2. **The user's Ctrl keys.** `keymap::apply` collects the one-keystroke `ctrl-<c>` bindings
   to an action (and `secondary-<c>` off macOS), not chords and not `none`, into the
   `UserCtrlKeys` global. The engine then leaves those keys to the IDE in every mode. A Vim
   mapping for the same key (`nmap <C-w> dd`) still takes it: a mapping is the user's
   explicit choice for Vim mode.
3. **VIM-15 is Covered:** `completion_menu_keys` (existing) checks the menu against `A`,
   Esc and Tab. One change keeps it so: with arrows now going through the engine in
   insert mode (ADR 1136), Up, Down, Left and Right go to the editor while the completion
   menu is open.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Timeouts everywhere but the leader and `g z [ ] Z`; user Ctrl bindings win** | — | Matches Vim; the user's keymap is respected | — | A user who binds `ctrl-d` loses Vim's `Ctrl-d` until they remove the line, which is what the line says |
| B. Timeouts everywhere, the leader too | — | A slow `<Space>ff` would run `<Space>` (a motion) | which-key users expect a wait | — |
| C. A setting listing Vim's Ctrl keys (IdeaVim's handler table) | — | Flexible | A new settings page | A new feature in the hardening window |
| D. Leave it (main) | — | `vmap jk` blocks `j`; `ctrl-w CloseTab` ignored | — | — |

## Tests
`crates/ide-ui/src/vim/tests/k2.rs`:
- `a_mapping_prefix_times_out_into_its_keys`: failed on main (`j waits for k, then times out`:
  the prefix never asked for a timeout).
- `the_leader_and_built_in_prefixes_wait`: passed on main (Covered; it now guards the
  exceptions).
- `ctrl_keys_the_keymap_binds_stay_the_ides`: failed on main (no Ctrl key was left to the
  IDE).
- `mapping_counts_noremap_and_held_keys`: failed on main. With `imap jk <Esc>`, `aj<Left>x`
  gave `aj¦xb`: the held `j` was typed after the arrow moved.
