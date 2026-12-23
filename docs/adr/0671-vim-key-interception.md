# 0671 — Vim keys come from a keystroke interceptor registered only while Vim is on; insert-mode typing passes through

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0454, 0670, 0681, 0684

## Context
Vim must see keys before the editor's key bindings (`d` must not type a `d`; `Ctrl-d` is
half a page, not the IDE's binding) but must never swallow the completion menu, snippet
placeholders, the refactor preview or the debugger keys, and Vim off must cost nothing.

## Research
- GPUI's `App::intercept_keystrokes` runs a callback for every keystroke before binding
  matching and text input; `cx.stop_propagation()` in it stops both.
- A GPUI key context (`Editor && vim_mode == normal`) with bindings for every Vim key was
  the other route: hundreds of bindings, no counts or operator-pending state, and Vim's
  mappings (`jk`) cannot be expressed as bindings with a timeout.
- `Window::dispatch_keystroke` replays a keystroke through the normal path.

## Decision
1. **One interceptor**, registered by `Editors::set_vim(true)` and dropped when Vim is off.
   With Vim off there is no callback at all.
2. **Only the focused active editor's keys**: the callback returns at once unless the
   active tab's focus handle is focused. Pickers, the palette, dialogs, the terminal and
   panels never see Vim.
3. **Insert mode passes through.** `Vim::passthrough` says yes to an insert-mode key that
   is not Esc, not one of the Ctrl keys insert mode uses (ADR 0681) and not the start of
   an insert mapping; the key then goes to the editor exactly as with Vim off (completion,
   auto-pairs, snippets, indentation).
4. **Keys Vim does not want go on**: `Vim::wants` refuses Cmd and Alt chords, function
   keys, the Ctrl keys normal mode leaves to the IDE (ADR 0681), and Esc with nothing to
   cancel, so Escape still closes the IDE's popups.
5. **The completion menu wins** in normal mode while it is open; in insert mode `Ctrl-n`
   and `Ctrl-p` move through it (`Effect::Completion`).
6. **Keys Vim hands back** (`Effect::Native`, e.g. a mapping prefix that did not complete)
   are dispatched again after the current one with a thread-local bypass flag.

## Alternatives considered
- **Key-context bindings** (above). Rejected.
- **An editor-level `on_key_down` listener.** Runs after the editor's own key handling
  for typed text; too late to stop `d` from being typed.

## Consequences
- Typing in insert mode does one interceptor call, a handful of comparisons and an
  occasional rope clone (O(1)); see ADR 0684 for the paired runs.
- A key is fed to the engine only if the engine wants it, so the IDE's shortcuts keep
  working in normal mode (Ctrl+S, Ctrl+P, Ctrl+Shift+P, F-keys).
