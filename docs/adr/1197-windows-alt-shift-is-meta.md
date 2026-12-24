# 1197 — On Windows and Linux, Alt with Shift is Meta; only Ctrl+Alt (AltGr) composes on Windows, Option on macOS

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review finding 12) · **Related:** ADR 1132 (Option and AltGr)

## Context
ADR 1132 sends a composed character (macOS Option+key, Windows AltGr) as typed, instead of
`ESC` + the key. It decided a keystroke was composed when its `key_char` differed from the
key's own character, which it computed as the upper case of the key when Shift was held.
GPUI on Windows reports Alt+Shift+8 on a US layout as key `8`, Shift, `key_char` `*`:
`*` is not `to_uppercase('8')`, so it looked composed and was sent as `*` alone. The
terminal and Vim lost Meta for every Alt+Shift digit and punctuation key (`ESC *`, `ESC !`,
`<M-*>`), which shells and TUIs bind (`:help <M-`, readline's `M-*`).

## Decision
`ide_term::keys` takes the platform as a value (`KeyOs`, `KeyOs::CURRENT` from `cfg`):
- **macOS:** Option composes, as before;
- **Windows:** only Ctrl+Alt composes (GPUI reports AltGr as Ctrl+Alt); Alt alone, with or
  without Shift, is Meta;
- **Linux:** nothing composes this way (X11 and Wayland report AltGr as its own level).

`composed_char_on` and `encode_key_on` take it, and `vim::keys::Key::from_gpui_on`; the
apps use `CURRENT`. In Vim, Alt alone with a printable `key_char` gives `<M-*>` for
Alt+Shift+8.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Decide by platform and modifiers** | — | Meta works on every layout; tests cover all three platforms on Linux | — | A Windows layout whose AltGr is not reported as Ctrl+Alt (none known) |
| B. Compare `key_char` with a layout table | Tables per layout | — | — | Layouts we have not listed |
| C. Leave it (main) | — | Alt+Shift bindings fail on Windows | — | — |

## Tests
`ide-term` `keys::tests::alt_shift_digits_and_punctuation_stay_meta` (Windows and Linux:
Alt+Shift+8 → `ESC *`, Alt+Shift+1 → `ESC !`, Alt+`;` → `ESC ;`; macOS Option+Shift+8 `°`
stays composed). Main: `[42]` where `[27, 42]` was wanted. `vim::keys` tests: Alt+Shift+8 on
Windows and Linux is `<M-*>`. A founder step on Windows is in `docs/demo/README-windows.md`.
