# 1132 — Characters a layout composes with Option or AltGr are characters, in Vim normal and visual mode and in the terminal

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-03 (im2), VSC-09 (im1), JB-09 (im3), ZED-05 (im2) · **Related:** ADRs 0454, 0670, 0681

## Context
GPUI's platform code reports keystrokes as follows (read in gpui 0.3's platform sources):
- **macOS:** Option gives the base `key` with `alt` and the composed character in
  `key_char` (Option+8 on a German layout: key "8", `key_char` "{").
- **Windows:** AltGr is reported as Ctrl+Alt, with the base key and the composed `key_char`
  (AltGr+Q on a German layout: key "q", `key_char` "@").
- **Linux (xkb):** AltGr is not a modifier; key and `key_char` are already the character.

The Vim key decoder and the terminal encoder looked at the modifiers first. Vim saw
`<M-8>` or `<C-M-q>` instead of `{` or `@`, so `f{`, `t@`, `r\`, `/[` and `ci{` failed on
German, French, Swiss, Polish and Nordic layouts. The terminal sent `ESC {` for `{`, so
`%{}` and `[1 | 2]` could not be typed in IEx.

Vim's own rule is `:help 'macmeta'`, off by default: Option keys are interpreted by the
keyboard layout and arrive as the characters they type. Terminal.app and iTerm2 do the same
by default.

## Decision
One function, `ide_term::keys::composed_char`, shared by the Vim decoder and the terminal
encoder. A keystroke is a composed character when:
- Alt is held and Cmd is not;
- `key_char` is one printable character other than space;
- `key` is one character (a named key never composes);
- the character is not the key's own (`b`, or `B` with Shift).

Then Vim gets `Key::ch(c)` and the terminal sends `c` as UTF-8, with no ESC and no control
code. Alt used as Meta (Alt+b on Linux and Windows: key "b", `key_char` "b") stays Meta.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Composed characters are characters (Vim's `'macmeta'` off)** | A few comparisons per key | Every layout types its characters | — | On macOS, Option+j is `∆`, not `<M-j>`: imported `<A-j>` mappings (LazyVim's line moves) need another key |
| B. A setting for "Option as Meta" | — | Choice for Meta users | One more setting | A new feature in the hardening window (ADR 0711): recorded under Not done |
| C. Per-layout tables | Large tables | Never complete | — | Breaks on custom layouts |
| D. Leave it (main) | — | `{` and `@` unusable on many layouts | — | — |

## Tests
- `crates/ide-term/src/keys.rs::option_and_altgr_characters_are_sent_as_typed`: German, French
  and ABC Extended macOS layouts, German, French AZERTY, Swiss and Polish Windows layouts,
  Linux AltGr, Meta and Cmd cases. Failed on main: the first case, macOS German `{`, gave
  `[27, 123]` instead of `[123]`.
- `crates/ide-ui/src/vim/keys.rs::option_and_altgr_characters_are_characters`: the same
  events as Vim keys. On main, macOS German Option+8 decoded as `<M-8>` (the decoder reads
  `key` when a modifier is held).

## Not done
- **Option as Meta (setting).** Ticket: "Vim: a setting to treat Option as Meta on macOS
  (`'macmeta'`), so `<M-j>` mappings work there; default off."
- **Windows AltGr against IDE shortcuts.** A `ctrl-alt-<key>` binding in keymap.txt
  still matches before the terminal or Vim sees the key. GPUI matches bindings on the
  keystroke, not on `key_char`. This is an upstream report.
