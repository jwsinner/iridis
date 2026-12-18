# 0372 — macOS app shell: menu bar with Quit, Cmd shortcuts shown as Mac glyphs, Finder's delete key, resident memory

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** macOS prep lane (Claude) under spec §13.0 · **Tickets:** macOS test build; B-07 (keybindings) owns customization later

## Context
I read ide-ui for what differs on macOS. Nothing has run on a Mac yet.
- **Key bindings.** `actions::init` already binds `cmd-` on macOS through `sk!`. The
  exceptions are deliberate: Ctrl+Tab, Ctrl+Space and the picker's Ctrl+N/P stay on
  Control, and back is `ctrl--` (Xcode's binding). The hover chord was `cmd-k ctrl-i`, a
  mix. The editor's own bindings (gpui-base `Input`) are Mac-aware: `cmd-c`, `cmd-z`,
  `cmd-shift-z`. The IEx console pastes with Cmd+V and sends no bytes for Cmd chords.
- **Shortcut text.** The palette, the empty editor's hints and the welcome button show
  Windows/Linux text ("Ctrl+Shift+P") on every OS.
- **Menu bar.** ide-ui never calls `set_menus`, so a Cocoa app gets an empty application
  menu: no Quit, no Hide. Cmd+Q is bound only in the `Workspace` key context, so with
  nothing focused (focus on the window root) it does nothing.
- **Files tree.** Delete is bound to `delete`, which on a Mac keyboard is fn+Delete.
  Finder uses ⌘⌫ (Move to Trash).
- **About / Performance** shows resident memory on Linux only (`/proc/self/statm`), and
  the 150 MiB idle target (tickets.md §3.2) is to be checked on every OS.

GPUI 0.3.0's macOS backend builds the bar from `App::set_menus`. It takes each item's key
equivalent from the keymap, and enables an item when its action is available
(`validateMenuItem`). `OsAction::{Cut, Copy, Paste, SelectAll, Undo, Redo}` give items
their standard selectors, so they work in native dialogs too.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Small, cfg-scoped fixes: an application menu (Hide ⌘H, Hide Others ⌥⌘H, Show All, Quit ⌘Q) and an Edit menu with the OS actions; a global Quit handler that asks the active window's Workspace (so unsaved files are still asked about); ⌘K ⌘I; ⌘⌫ deletes in Files; `actions::shortcut_label` turns the stored Windows text into Mac glyphs (⌃⌥⇧⌘) following the bindings above; resident memory from `proc_pidinfo(PROC_PIDTASKINFO)`** | Nothing on a hot path; labels are made only while the palette renders | No new dependency (libc and gpui_platform are already in the tree) | Mac users see Mac shortcuts | Tooltips on navigator icons still say "Ctrl+…" (left for B-07) |
| B. Derive every label from the keymap (`bindings_for_action`) | Same | One source of truth | Same, and tooltips too | Touches every place that shows a shortcut. That's B-07's work |
| C. Leave it for F-01 | — | The founder's first test fights the menu bar and the shortcuts | Poor | — |

## Decision
Option A, all in `#[cfg(target_os = "macos")]` code or `cfg!` branches, so Linux and
Windows behave as before:
- `crates/ide-ui/src/macos.rs`: `init` (menus, global Hide/Show and the Quit fallback) and
  `resident_memory_mib`.
- The Quit fallback runs only when no window handled `Quit`. It finds the active window's
  `Workspace` under gpui-base's `Root` and calls `confirm_close(true, …)`, the same path
  as ⌘Q and the window's close button.
- `actions::shortcut_label` maps on macOS. Ctrl → ⌘ except Tab, Space, PgUp and PgDn,
  which stay ⌃. Alt+Left → ⌃-, Del → ⌘⌫. Glyphs go in Apple's order ⌃⌥⇧⌘. Tested on Linux
  through the pure `mac_label`, including a check that no palette entry keeps "Ctrl" or
  "Alt".
- Resident memory is the same quantity as on Linux. Activity Monitor's "Memory" column is
  the physical footprint, which differs. The README says which one About shows.

## Consequences
- Only a Mac can confirm the menu bar's look, that ⌘Q asks about unsaved files from every
  focus state, and that the Edit menu items enable in the editor.
- B-07 (keybindings) should replace the stored strings with keymap-derived labels and fix
  the navigator tooltips.
- The 150 MiB idle check can now be read on a Mac from About / Performance.

## How to overrule
Drop the `macos::init` call in `main` to remove the menus. `shortcut_label` is the one
place for label text.
