# 0453 — The shell restyle: unified toolbar, navigator, tabs, dock, status bar; primary actions always visible

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for U-01/B-07, under spec §13.0 · **Tickets:** U-01

## Context
With tokens and palettes in place (ADR 0451), the views themselves had to change: the
window had no toolbar (project, branch and run lived in the status bar or the palette),
panel headers were upper-case labels, tabs were boxes, and two flows (toolchain install,
replace in project) put their confirm button where a long list could scroll it away — the
founder missed the Hex panel's Add button the same way.

## Decision
- **Unified toolbar** (`workspace_chrome.rs`), 40 px, `chrome` surface: the project widget
  (Open Folder…) and the branch widget with its change count (Changes) on the left; a
  search field that opens Quick Open, with its shortcut, in the middle; Run (green when the
  folder is trusted), Run All Tests, Stop (while something runs), and toggles for the
  navigator, the terminal and the palette on the right. Every control dispatches an
  existing action, has a tooltip with its shortcut, and is also in the palette.
  - **macOS:** the toolbar is the title bar. `TitlebarOptions { appears_transparent: true,
    traffic_light_position: (14, 13) }` and `app_owns_titlebar_drag`; gpui-kit's `TitleBar`
    gives the 80 px leading inset for the traffic lights, dragging and double-click to zoom.
  - **Windows and Linux:** the native caption stays; the toolbar sits under it. Windows'
    snap layouts and accessibility come with the native caption; Mica was not adopted
    (ADR 0450).
- **Navigator:** a 36 px header (the tab strip's height, so the bottoms line up) with the
  icon tabs (ADR 0324) as 26 px square buttons, the active one filled with `selected`;
  the title in Title Case. Tree rows (files, tests) are 22 px with rounded, inset
  selections: accent-tinted when the tree has focus, grey when not — the visible focus
  for keyboard users of the trees.
- **Editor tabs:** the active tab is the editor surface with a 2 px accent underline,
  inactive tabs muted on the panel surface, an 18 px close button, a dot for unsaved.
- **Bottom dock:** a 36 px header with Title Case tabs, count badges and live dots, and a
  close button.
- **Status bar:** 26 px `chrome` strip of rounded hover items; project and branch moved to
  the toolbar; "line:col".
- **Banners:** trust and toolchain banners are tinted (warning tint over the panel) with
  an icon, a title, body text and actions.
- **Toolchain doctor and installer:** a hero card with a tinted health icon, sections in
  cards, a centred 52 rem column, and a sticky footer.
- **Palette and Quick Open:** borderless search field (the popover is the frame),
  shortcut chips from the live keymap (ADR 0454), one shadow.
- **Empty states:** a large muted icon, a title and one line of help (welcome, runtime,
  tests).
- **The primary-action rule:** a view whose content can scroll puts its primary actions in
  `design::ui::footer`, which never scrolls; the primary button is last (trailing edge on
  macOS and Windows alike), Cancel before it; a destructive or irreversible action has a
  confirm step whose footer states what will happen ("12 replacements in 3 files";
  "Install" and the exact Elixir and Erlang/OTP versions). Applied to the toolchain installer and to
  Replace in Project. The Hex views (C-15) follow in phase 2.
- **Phase 2 (after P-08 and C-15 merge):** editor gutter and scroll bar, the Hex package
  views and the dependency fetch panel. Until then those files got only mechanical token
  switches where they were safe, and sit in the lint allowlist.

## Consequences
- Every restyled surface has before/after screenshots in both themes
  (`docs/demo/img/u01-*.png`, Linux, Xvfb).
- Tooltips are built once (`OnceLock`); the toolbar allocates nothing per frame beyond
  GPUI's element tree. Frame cost and launch numbers: docs/perf/u-01-design.md.
