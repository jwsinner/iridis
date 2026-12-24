# 1159 — Terminal output: binary floods parse in short slices with bounded memory; graphemes keep their cells

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (VSC-21, ZED-29, ZED-35, VSC-22, ZED-13 output side) · **Related:** ADRs 0410, 0413

## Context
- **VSC-21.** `cat` of a binary file froze VS Code's terminal at 100 % CPU. Iridis parses PTY
  output in `FEED_SLICE` (16 KiB) pieces under the screen lock that the UI thread takes to
  copy the screen. Nothing measured a flood.
- **ZED-29.** Regex link detection hung on URL-like output. Iridis's scanner is hand-written;
  batch N widened it (ADR 1153) and kept it linear.
- **ZED-35.** Accents and emoji ZWJ sequences.
- **VSC-22, ZED-13.** ConPTY: first input lost, `cls`, resize, Ctrl+C. Windows only.

## Decision
No code change for the terminal's output side. Tests pin the behaviour:
- **Flood.** 32 MiB of random bytes in 16 KiB slices (release): 43.7 MiB/s at a load of 9,
  worst slice 1.5 ms. That leaves the UI thread most of each 16 ms frame. Memory grows by
  under 64 MiB over the flood, bounded by the scrollback. A reset afterwards gives a working
  screen.
- **Graphemes.** An accent joins its letter's cell. `👩‍💻` takes 2 + 2 cells, as `wcwidth`
  counts it, so the cursor agrees with shells and line editors. It is drawn as its two parts
  (alacritty_terminal keeps one character and its zero-width followers per cell). `漢` takes
  2 cells. The cursor ends at column 10 for `é 👩‍💻 漢|`.
- **ConPTY.** Review only. `ide-term` resizes through alacritty_terminal's ConPTY backend and
  sends Ctrl+C as `\x03` to the PTY. These stay founder checks.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep wcwidth cells; test them** | — | Cursor and text agree with the shell | ZWJ emoji drawn as parts | — |
| B. Grapheme clustering (mode 2027) | — | Programs must opt in | One glyph | Disagrees with every shell that does not opt in |

## Consequences
- **Tests:** `ide-term/tests/flood.rs::a_binary_flood_parses_in_short_slices_with_bounded_memory`,
  `conformance.rs::graphemes_keep_their_text_and_the_cursor_agrees`,
  `links::tests::pathological_lines_scan_in_linear_time`.
- **Not mine:** terminal key input (holding Backspace, ZED-29's second half) is batch K2's.
