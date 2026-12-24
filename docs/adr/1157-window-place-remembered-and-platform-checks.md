# 1157 — The window's place is remembered and clamped to the screens; fonts, clipboard and Neovim on each platform

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (ZED-20, ZED-21, ZED-18, ZED-08, ZED-37; founder checks for ZED-03, ZED-04, ZED-16, ZED-17, ZED-27, ZED-28, ZED-34, JB-20) · **Related:** ADRs 0453, 0660, 1154

## Context
- **ZED-20.** Every launch opened at 1360 × 860, centred. Nothing was remembered.
- **ZED-21.** With no display information (Wayland), the fallback was 1360 × 860 at the
  origin, taller than a 1280 × 800 logical laptop screen.
- **ZED-18.** A font family that is not installed: `design::fonts::pick` already fell back
  to the default and logged it. Nothing ran it end to end.
- **ZED-08.** GPUI's X11 clipboard read is synchronous on the UI thread and can wait up to
  4 s for a slow selection owner (`gpui_platform_linux` `x11/clipboard.rs`,
  `LONG_TIMEOUT_DUR`).
- **ZED-37.** `ide-nvim` looked in the right config folders, but its Windows and macOS
  branches were behind `cfg!` and never tested on Linux. It also missed Chocolatey, Scoop's
  global shims, MacPorts and nix-darwin.

## Decision
- **Window place.** At close, `window_fit::save` writes `window.txt` in the data folder:
  `windowed|maximized|fullscreen x y width height`, in logical px, through the safe writer.
  At start it is read (one small file) and clamped:
  - it goes onto the screen it overlaps most, or is centred on the primary one when no
    screen overlaps it (a monitor unplugged);
  - it is no larger than that screen's work area less the platform frame, and no smaller
    than 640 × 400;
  - it is moved wholly inside the work area.

  Without screens it keeps the saved size only. Driven and measured runs ignore it, so
  their numbers and clicks do not depend on an earlier run.
- **No screen information.** The first window is 1280 × 720.
- **Fonts.** No change in code. The `save-then-quit` journey now starts with
  `ui.font_family No Such Font` and `editor.font_family No Such Mono`. It edits and saves
  as before, and checks that the fallback was logged.
- **Clipboard.** Iridis reads the clipboard only on an explicit paste: the editor's paste,
  the terminal's paste, Paste as Readable Output, and Vim's `p`, which reads it lazily. It
  never reads it on focus or on a timer. The stall itself is GPUI's. Worth filing upstream:
  an async clipboard read on X11.
- **Neovim.** `usual_dirs_for` and `config_dir_for` take the OS as a parameter, so Linux
  tests both branches. Added: `C:\ProgramData\chocolatey\bin`, `C:\ProgramData\scoop\shims`,
  `/opt/local/bin` (MacPorts) and `/run/current-system/sw/bin` (nix-darwin).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One global place, clamped at start** | One small read | The window is where it was left | Matches native apps | A second window opens at the same place |
| B. Per project, in the session | Same | Opening another folder moves the window | — | A command-line folder resets it |
| C. The platform's own restoration (`native_window_state`) | — | Only on macOS | Native | Not on Linux or Windows |

## Consequences
- **Tests:** `window_fit::tests::a_remembered_place_that_fits_is_kept`,
  `a_remembered_place_is_clamped_to_the_screens_there_are_now`,
  `without_screens_the_size_fits_a_small_laptop`,
  `the_place_file_round_trips_and_rejects_garbage`; the `save-then-quit` journey (fonts);
  `ide-nvim` `locate::tests::windows_and_macos_places`.
- **Not handled:** X11 with several monitors. GPUI reports one display for the whole root
  window, so a window can be clamped only to that rectangle (a founder check).
- **Founder checks:** listed in the demo READMEs.
