# 0685 — Vim mode fills Keys for This View; `?` stays search backward and the sheet is `<leader>?`; splits and `<C-w>` are requests to the IDE

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0700 (Keys for This View), 0678, 0679, 0681; N-01, B-07

## Context
N-01 added Keys for This View with a provider hook for Vim mode (ADR 0700). Its `?`
binding is left out of the editor (`!Input`), and V-01 decides what `?` does in normal
mode. N-01 also binds Alt+Enter to Apply Suggested Fix. B-07 (editor split groups) is
queued after V-01, which must leave a clean hook for `:sp`, `:vsp` and `<C-w>`.

## Decision
1. **The provider.** `editor::vim_keys::VimKeysProvider` is registered once per app
   (`register_keys_provider`, next to `keymap::apply`). While Vim mode is on and the
   focused view is an editor (`Input`, `mode == editor`), it returns two sections, listed
   before the keymap's:
   - "Vim: Normal mode": the essentials (modes, motions, operators, text objects with
     `ie`/`ae`, search, registers and macros, `:w :q :e :s`);
   - "Vim: IDE keys": every normal-mode mapping that runs an action, from the defaults and
     the user's keymap.txt lines, labelled with the palette's names and the leader shown as
     "Space".
   With Vim off it returns nothing.
2. **`?` in normal mode is search backward**, as in Vim. A Neovim user types `?` to search,
   and taking it would break that habit on day one. The sheet is `<leader>?` (Space ?) and
   `<leader>sk` (LazyVim's "search keymaps"); the palette and Ctrl/Cmd+K Ctrl/Cmd+S still
   open it.
3. **Alt+Enter is never taken.** Normal and visual mode refuse Alt chords (ADR 0681), and
   insert mode passes them through, so Apply Suggested Fix works in every mode. A test
   covers it with Ctrl+S, Ctrl+Shift+P, Cmd chords and F-keys.
4. **The split hook.**
   - `:sp`, `:new`, `:vsp`, `:vnew` (with an optional file) and `<C-w>s`/`<C-w>v` emit
     `ExEffect::Split { vertical, path }`.
   - The other `<C-w>` commands emit `ExEffect::Window(key)` (`h j k l w W p t b`, `q c`,
     `o`).
   - Until B-07, the adapter says there are no splits (and opens the file), moves between
     tabs for the moves, and closes the tab for `q`/`c`. B-07 only changes those few lines
     in `vim_keys.rs`; the engine is done.

## Alternatives considered
- **`?` opens the sheet in normal mode.** Rejected (above). IdeaVim and VSCodeVim keep `?`
  too.
- **Show only the current mode's keys.** The provider has no window and no editor at hand.
  Normal mode is where people look up keys, and the essentials fit one section.
- **Keep the split commands as messages in the engine.** Rejected: B-07 would have to
  change the engine.

## Consequences
- The sheet follows the user's Vim mappings without restarting.
