# 0633 — Help: a macOS Help menu, a toolbar Help button on Windows and Linux, and palette commands

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-05a, under spec §13.0 · **Tickets:** F-05a · **Related:** ADRs 0453 (toolbar), 0372 (macOS menus), 0631, 0634

## Context
F-05a adds two commands that testers must be able to find without being told:
**Export Diagnostics…** and **What's New and Shortcuts**. Iridis had no Help menu. macOS
has a menu bar with Iridis, File and Edit (ADR 0372). Windows and Linux have no menu bar,
only the unified toolbar (ADR 0453) and the command palette.

## Research
- **macOS (HIG):** every app has a Help menu as the last menu. AppKit adds the menu
  search field to the menu titled "Help". Xcode's Help menu holds the documentation,
  release notes and "Report an Issue"; IntelliJ's adds "Collect Logs and Diagnostic
  Data", "What's New", "Keymap Reference" and "Show Log in Finder".
- **Windows and Linux IDEs:** IntelliJ's New UI hides the main menu behind a hamburger
  button. VS Code puts Help in the menu bar, or behind the title-bar menu when the menu
  bar is hidden. Zed (also on GPUI) shows its application menu from the title bar on Linux
  and Windows. A small "?" button at the trailing edge of a toolbar is a common pattern in
  Windows apps (Office, Settings) and needs no menu bar.
- **The palette** is where Iridis users already look (every action must be reachable by
  keyboard: `every_action_is_reachable_by_keyboard`).

## Decision
1. **Actions** `iridis::ExportDiagnostics` and `iridis::WhatsNew`, with palette entries
   "Export Diagnostics…" (aliases: help, bug, report, issue, support, zip, logs, system
   info) and "What's New and Shortcuts" (help, welcome, keys, keyboard, cheat sheet,
   release notes, first run). No default key: these are rare commands, and the keymap
   file can bind them.
2. **macOS:** a Help menu after Edit, in this order:
   - What's New and Shortcuts
   - (separator)
   - Export Diagnostics…
   - Open Log Folder
   - (separator)
   - Elixir Toolchain…
   - About / Performance
3. **Windows and Linux:** a ghost "?" (`circle-question-mark`) button at the toolbar's
   trailing edge, after the Command Palette button, with the tooltip "Help". It opens a
   dropdown with the same items as the macOS menu, dispatched from the workspace's focus
   handle (`action_context`) so they work wherever focus is. macOS doesn't show the
   button, because the menu bar has Help.
4. The first-run sheet's footer and the release notes name these paths.

## Alternatives
| Option | For | Against | Verdict |
|---|---|---|---|
| A. macOS Help menu + toolbar "?" elsewhere + palette (chosen) | Native on each OS; discoverable; no new chrome on macOS | Two places to keep in sync, with the same items in the same order | **Chosen** |
| B. Palette only | Nothing new in the chrome | Testers who don't know the palette can't find "how do I report this" | Rejected |
| C. A hamburger main menu on Windows/Linux | Room for every menu | A bigger change than F-05a. U-01's toolbar is deliberately sparse | Deferred |
| D. The "?" button on macOS too | One layout | Duplicates the menu bar, and Xcode and macOS apps don't do it | Rejected |

## Consequences
- The toolbar gains one icon button on Windows and Linux. The dropdown is built only when
  opened.
- New help-like commands go into both lists. A later menu-bar ticket can move the
  dropdown into a real menu.
