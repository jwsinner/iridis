# 1274 — Replace mode shows an input method's composition and takes it out at the commit

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Z, under spec §13.0 · **Tickets:** hardening Z (review of batch U, finding 5) · **Related:** ADRs 1133, 1227

## Context
ADR 1227 sends what an input method commits in Replace mode to the engine as keys. Its
composition (pre-edit) was dropped: `VimInput::replace_and_mark_text_in_range` returned
early, so the editor reported no marked text. The review guessed that the platform then
thinks nothing is being composed and sends Enter and Backspace to Vim during a composition.

## Research (gpui-fast 0.1.23, read; no Mac or Windows here)
- **macOS** (`gpui-fast-macos` `window.rs`, `handle_key_event`): `is_composing` is
  `input_handler.marked_text_range().is_some()`. A key goes to the input context first only
  when composing, or when it is printable and an input source is active, or when it has no
  `key_char`. Enter has `key_char` `"\n"` (a control character), so with no marked text it
  goes to the app's key handling first: Vim's Replace-mode Enter splits the line while Kotoeri
  or Pinyin still holds the composition. Backspace has no `key_char` and goes to the input
  method first either way. **Confirmed by reading for Enter.**
- **Windows** (`gpui-fast-windows` `events.rs`): during an IMM32 composition key-downs come
  as `VK_PROCESSKEY`, which `get_keystroke_key` maps to no key (`MapVirtualKeyW` gives 0), so
  no key reaches Vim; the pre-edit was simply not drawn.
- **Linux** (X11, Wayland): the client keeps its own `composing` flag; keys are routed by it,
  not by marked text. Only the drawing was missing.
- gpui-base (`input/base/state.rs`): marked text emits no edit event; a pre-edit replaced by
  `""` puts the text back and an `unmark_text` then emits nothing (the text is as before) and
  leaves no undo entry (`is_noop_batch`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Show the pre-edit through the editor's own handler; at the commit (or when the platform ends the composition keeping it) take it out, then feed the committed text to the engine as keys** | none: no edit events, no undo entries | Enter, Backspace and Esc go to the input method while composing, as in insert mode | the composition is drawn where it will go | the pre-edit is drawn inserted, not over the characters it will replace |
| B. Report a fake marked range without text in the buffer | — | — | nothing drawn | the input method reads text and bounds for a range that holds other text |
| C. Leave it (ADR 1227) | — | Enter during a composition splits the line on macOS | nothing drawn | — |

## Decision
**A**, in `editor/vim_input.rs`: in `TextRoute::Replace`, `replace_and_mark_text_in_range`
goes to the editor; `replace_text_in_range` and `unmark_text` take the composition out
(`drop_composition`: replace it with nothing, unmark) and send the text to the engine. The
command line still drops its composition (it is not drawn in the editor).

## Consequences
- No test here can run a macOS or Windows input method: founder steps "Vim Replace mode with
  an input method (hardening Z)" in `docs/demo/README-macos.md` (Kotoeri, Pinyin: Enter and
  Backspace during a composition) and `README-windows.md` (Microsoft Pinyin, Japanese IME).
- Known limitation: on the command line (`/`, `:`) a composition is still not drawn, and on
  macOS Enter during one there reaches Vim.
