# 0452 — System fonts per OS, and live appearance settings (theme, font family and size, zoom)

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for U-01/B-07, under spec §13.0 · **Tickets:** U-01, B-07

## Context
gpui-kit's defaults are `.SystemUIFont` for the UI and a generic monospace for code. On
macOS that resolves, but code fell back to Menlo at gpui-kit's size; on Windows the UI font
was Segoe UI at 16 px. A native app uses the OS's UI font at the OS's size and the OS's
code font, and lets the user pick others. B-07 also asks for a theme choice that can
follow the OS, and for sizes that apply live.

Bundling fonts was rejected in ADR 0450: 300–600 KB each, and the fontdb parse at startup
(ADR 0333) grows with every face loaded.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. OS fonts by candidate list, probed through GPUI's text system; settings keys for theme, families and sizes; zoom commands; settings file applied on save** | No bytes added; the probe is a few `resolve_font` lookups at startup (measured: within noise of `launch.cold`) | Plain `key value` lines in the existing settings file | Native type on each OS; user control | A family that is not installed must never reach GPUI (it panics on some platforms) |
| B. Bundle Inter and JetBrains Mono | +~1 MB, slower first frame | — | Same look everywhere, but not native | Licence notices for fonts |
| C. Keep gpui-kit defaults | — | — | Non-native sizes on Windows | — |

## Decision
Option A.

- **Candidates** (`design/fonts.rs`), first installed wins:
  - macOS: UI `.SystemUIFont` (San Francisco); code `.AppleSystemUIFontMonospaced`
    (SF Mono), then `SF Mono`, then `Menlo`.
  - Windows: UI `Segoe UI Variable Text`, `Segoe UI Variable`, `Segoe UI`; code
    `Cascadia Mono`, then `Consolas`.
  - Linux: unchanged (gpui-kit's resolution; the founder asked for no change there).
- **Installed?** gpui-kit's own test: a family is installed when `resolve_font(family)`
  differs from `resolve_font(<a family that cannot exist>)`. A user family that is not
  installed is ignored with a log line, never handed to GPUI.
- **Sizes:** UI 13 px (range 10–22), code 13 px (8–32). The window rem is
  `16 × ui_size / 13`, so every rem token (ADR 0451) scales with the UI size; code size is
  gpui-kit's `mono_font_size`.
- **Settings keys** in `settings.txt` (ADR 0274's file): `ui.theme system|light|dark`,
  `ui.font_family`, `ui.font_size`, `editor.font_family`, `editor.font_size`. A missing key
  means the OS default. The default theme is `system` on macOS and Windows and `dark` on
  Linux (Linux has no reliable appearance signal in every desktop; dark was the default).
- **Live:** `Theme: Light`, `Theme: Dark`, `Theme: Follow System`, `Toggle Light/Dark Theme`,
  `Zoom In`/`Zoom Out`/`Reset Zoom` (Ctrl/Cmd `=` `-` `0`), and `Open Settings File`
  (Ctrl/Cmd `,`), which opens the file in an editor tab (with a commented list of the
  appearance keys the first time). Saving that tab applies its appearance at once. The
  window observes the OS appearance and follows it when the theme is `system`. Each change
  is one `Theme::update` and a refresh; writes to the file happen off the UI thread.

## Consequences
- macOS gets San Francisco and SF Mono; Windows gets Segoe UI Variable and Cascadia Mono;
  nothing is bundled (the notices say so).
- Startup: one settings read (already there) and at most six font lookups; measured in
  docs/perf/u-01-design.md.
