# 0032 — UI theme: gpui-component's default dark/light themes, dark by default, one toggle

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-04

## Context
The demo needs a dark default and a light/dark toggle. Colors must reach the editor's syntax
highlighting and our custom rows (tree, outline, pickers, tabs, status bar).

## Research
- gpui-component 1.0 has `Theme::change(ThemeMode)`, which ships matched dark and light
  palettes and syntax highlight themes. Its `ThemeRegistry` loads JSON themes from a
  directory.
- All gpui-component widgets and the editor read `cx.theme()`. If our views read the same
  `ActiveTheme` fields (`background`, `foreground`, `muted_foreground`, `accent`, `border`,
  `list_active`, the mono font…), one switch recolors everything.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Built-in default dark/light, toggled with `Theme::change` + `refresh_windows` | No theme files to load at startup | Zero theme code; one function | Consistent with every widget; syntax colors match | Generic look, not an "Iridis" identity yet |
| B. Our own JSON themes through `ThemeRegistry` | File I/O and parsing at startup (small) | Need a theme-authoring workflow now | Distinct identity | Unreviewed palettes; contrast not checked |
| C. Our own color constants in ide-ui | None | Fast to start | Breaks the widgets, which don't read our constants | Two sources of truth |

## Decision
Option A.

- `theme::init` sets dark.
- **Toggle Theme** (command palette; aliases `theme`, `dark mode`, `light mode`) switches modes and
  refreshes the windows.
- Our views read only `ActiveTheme` fields. That includes the outline kind badges, which use
  the theme's `cyan`, `blue` and `magenta`.

## Reasoning
1. Performance: nothing to load.
2. Developer experience: no theme format to own yet.
3. UI polish: syntax colors, widgets and our rows always agree.

## Consequences
- The mode isn't persisted across runs yet: it starts dark each time.
- A branded theme can later be a `ThemeRegistry` JSON file. Our views need no changes.

## How to overrule
Add a theme JSON and call `Theme::change` with it in `theme.rs`. Nothing else changes.
