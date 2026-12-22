# 0634 — First-run sheet: once per edition after the first screen, shortcuts from the live keymap, no startup cost

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-05a, under spec §13.0 · **Tickets:** F-05a · **Related:** ADRs 0110 (stages), 0451–0454 (design system, keymap), 0633

## Context
F-05a asks for a short what's-new and shortcuts sheet:
- shown once on the first launch, and reachable later from Help;
- polished to IntelliJ/Xcode level, with the design system;
- shortcuts per platform (⌘ on macOS, Ctrl elsewhere) taken from the real bindings, not
  hard-coded;
- no slower startup, measured with `ttw`.

## Research
- **Xcode** shows "What's New in Xcode" once per major version, as a sheet over the
  welcome window: a list of features with icons and a Continue button. **IntelliJ**
  opens a "What's New" editor tab after an update, and has Help → Keyboard Shortcuts PDF
  (per OS keymap). **VS Code** opens a Welcome page with "Show welcome page on startup"
  and keeps the keyboard reference in Help.
- All of them show it **after** the main window is usable, never as a splash in front of
  it.
- **Iridis's startup path:**
  - `theme::init` already reads `settings.txt` once, before the window (ADR 0452);
  - `ttw.s1` (`editor.file_visible`) is marked in `Workspace::maybe_ttw_s1` once the
    tree and the restored file are drawn;
  - with no folder, the first frame (`ui.first_frame`) is the first screen.
- **Bindings** are in `actions::default_bindings()` (the `sk!` macro: `cmd` on macOS,
  `ctrl` elsewhere), and a user `keymap.txt` is applied on top of them
  (`keymap::apply`). `cx.key_bindings().bindings_for_action()` returns them in the order
  they were added, the last one winning. `keymap::format_keys` writes Apple's glyphs on
  macOS and `Ctrl+Shift+P` elsewhere.

## Decision
1. **Once per edition:**
   - A new settings key, `ui.whats_new_seen <edition>`. The build's edition is
     `whats_new::EDITION` (`alpha-1`); bumping it shows the sheet again.
   - `theme::init` passes the value it already read to `whats_new::init`, so deciding
     costs no I/O and no extra file read.
   - Opening the sheet at startup records the edition with a background
     `Settings::update`.
2. **After the first screen, never before:**
   - `Workspace::render` asks `maybe_whats_new` only after the first frame, and only
     while the sheet is pending. The first screen is the welcome page (no folder) or
     `ttw.s1`.
   - Another dialog (the trust prompt) goes first; the sheet waits until it closes.
   - The sheet opens on the frame after the first screen (`on_next_frame`).
   - `maybe_ttw_s1` and the first frame each request one more render while the sheet is
     pending, so the welcome page, which otherwise renders only once, still opens it.
3. **Never in an automated run:** any perf driver (`perf::any_driver()`) or the UI driver
   (`GPUI_KIT_DRIVER`) turns it off. `IRIDIS_WHATS_NEW=1` forces it (screenshots), and
   `0` turns it off.
   - Plain `IRIDIS_TRACE` runs (the `ttw` scenarios) are first launches with a fresh data
     folder, so they do get the sheet. It opens after `editor.file_visible`, and those
     runs exit at that marker.
4. **Content:** a 780 px dialog (gpui-kit's, which scrolls on small windows) with:
   - a hero row: a `sparkles` icon on the info tint, "Welcome to the Iridis alpha" and
     one line;
   - **What's New:** eight features in a two-column grid, each with a Lucide icon, a
     title and two lines. They are the debugger, refactoring, the macro viewer, live
     reload, the test cockpit, the runtime view, generators and New Project.
   - **Keys Worth Knowing:** sixteen rows in two columns, with key chips (`ui::kbd`). A
     right-aligned hint says the keys can be changed (Settings → Open Keymap File).
   - a footer naming Help → What's New and Help → Export Diagnostics, and a primary
     **Get Started** button. Escape and × also close it.

   Everything uses design tokens. The lint allows no literal sizes except named
   constants.
5. **Shortcuts from the live keymap:**
   - Each row names an action. The sheet shows the action's bindings at the time it
     opens: at most two, in the order added, the user's line last (Command Palette shows
     `Ctrl+Shift+P or F1`, Rename `Shift+F6 or F2`), formatted for the OS.
   - A row with no binding is dropped.
   - A unit test checks that every row has a default binding and that the macOS label has
     no `Ctrl+`/`Alt+` and the others no `⌘`.
6. **Help → What's New and Shortcuts** (ADR 0633) opens the same sheet at any time.

## Measured
Release builds of main (`b2cca2e`) and this branch, in `iridis-linux-run:spike` (Xvfb
1440×900, Mesa llvmpipe), with a fresh `IRIDIS_DATA_DIR` per launch so every launch is a
first launch with the sheet pending.
- 50 interleaved pairs per scenario (two batches of 20 and 30), the order flipped each
  pair, load 8–13 on 16 threads.
- `library`: `fixtures/library` with `lib/sample_bank/account.ex`, trusted for perf. It
  exits at `editor.file_visible`.
- `empty`: an empty folder, which exits at `ui.first_frame`.

| Stage | main p50 | branch p50 | main p95 | branch p95 |
|---|---|---|---|---|
| `ttw.s1` (library) | 94.8 ms | 93.8 ms | 110.4 ms | 115.5 ms |
| `launch.cold` (empty) | 90.0 ms | 89.1 ms | 106.2 ms | 116.3 ms |

The p50s are within 1 ms. The p95s of 50 samples on a shared, loaded host swing both
ways: the 30-pair batch alone gave branch p95s 2.5 and 7.3 ms *below* main. By
construction, the sheet costs nothing before these markers: one atomic load per render
until it opens. A release first launch, checked by screenshot, shows the sheet over the
restored project and writes `ui.whats_new_seen alpha-1`.

## Alternatives
| Option | For | Against | Verdict |
|---|---|---|---|
| A. Dialog after the first screen, once per edition, live keymap (chosen) | Zero cost before `ttw.s1`; familiar (Xcode's sheet); always accurate keys | One frame of dialog layout right after the first screen | **Chosen** |
| B. A welcome editor tab (IntelliJ, VS Code) | Can stay open | Takes the restored file's place, or adds a tab the user must close; worse when a folder opens | Rejected |
| C. Show before the window is usable (splash) | Can't be missed | Delays work; every IDE avoids it | Rejected |
| D. A hard-coded shortcut table per OS | Simple | Drifts from `actions.rs` and ignores the user's keymap; the ticket forbids it | Rejected |
| E. A separate "seen" marker file | Independent of settings | One more file read at startup; settings is already read | Rejected |

## Consequences
- Changing the sheet's content means bumping `EDITION`.
- A new headline action belongs in `SHORTCUTS`; the test fails if it has no default
  binding.
- First-launch perf runs now open a dialog after `ttw.s1`. Scenarios that measure after
  `ttw.s1` with a fresh data folder (`ttw.s3`/`s4`) run with the dialog open. Nothing
  waits on it, but `IRIDIS_WHATS_NEW=0` exists if a scenario ever needs a bare window.
