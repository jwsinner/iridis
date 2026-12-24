# 1133 — Outside insert mode, text the platform commits (dead keys, input methods) is fed to Vim as keys, and the input method is not preferred for printable keys

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-04, part of VIM-09 (im2) · **Related:** ADRs 0670, 0672, 1132

## Context
Vim's key interceptor (`cx.intercept_keystrokes`) sees key-down events. Text that arrives
through the platform's text input path goes to the focused element's input handler, the
editor, which inserts it. That path is taken by:
- **dead keys:** `^` then `w` on a German Linux layout commits `^`. On X11 the key-down has
  key `dead_circumflex` and no `key_char`; the commit comes through `handle_ime_commit`.
- **input methods:** Pinyin, Kotoeri, Microsoft IME, ibus.

So in normal mode a dead key or a CJK input method typed text into the buffer, which Vim
never does. GPUI's own documentation for `InputHandler::prefers_ime_for_printable_keys`
says a Vim normal mode should return false.

## Decision
1. **A routing input handler.** While Vim is outside insert mode, the editor pane registers
   `VimInput` after the editor's own handler; the platform uses the last one registered.
   `VimInput` wraps the editor's handler and delegates everything except:
   - committed text (`replace_text_in_range`) goes to `Vim::feed_text`, as keys: a newline is
     Enter, a tab is Tab, other control characters are dropped;
   - preedit (`replace_and_mark_text_in_range`) and paste through the input path are ignored;
   - `prefers_ime_for_printable_keys` is false in normal and visual mode, so on macOS keys
     reach Vim before an active input method composes them.
2. **The route follows the mode** after every key (`TextRoute::Editor` in insert and replace
   mode, `Keys` in normal and visual mode, `Cmdline` on the command line). If the mode
   changed between the frame and the commit, the editor inserts the text after all.
3. In insert mode nothing changes: the editor's own handler is the platform's.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A wrapper handler registered outside insert mode** | One extra element per focused pane, only in Vim mode | Dead keys and input methods act as keys (`^`, `~`, `r` with a composed character) | No stray text | Depends on GPUI's rule that the last handler registered wins (documented, stable since 0.2) |
| B. Make the editor refuse text input outside insert mode | — | Commits would be lost, not keys | — | Needs gpui-base changes (`accepts_text_input` is the focus state) |
| C. Undo text inserted in normal mode | Extra edits | Flicker and undo noise | Poor | Races the editor |
| D. Leave it (main) | — | Dead keys and input methods type into the buffer | — | — |

## Tests
`crates/ide-ui/src/vim/tests/k2.rs::text_committed_in_normal_mode_is_keys`: `^` and `~` act as
motions, `f` and `r` take a composed character and an input method's commit, and control
characters are not keys. Failed on main: there was no way for committed text to reach Vim
(the test's `feed_text` returned false on a main shim). The wrapper is exercised by the
journeys; the platform paths are founder steps in `docs/demo/README-macos.md` and
`README-windows.md`.

## Not done
- **Windows Microsoft IME and Linux ibus in normal mode (VIM-09).** On those systems the input
  method composes before the key-down reaches GPUI's interceptor, and GPUI has no way to
  turn an input method off per mode. Committed text now arrives as keys (`j` and `k` from a
  Pinyin commit move the cursor), but the composition window can still open. Upstream:
  "GPUI: let an input handler turn the IME off (or ask the platform to) for a non-text mode."
