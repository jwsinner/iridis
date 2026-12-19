# 0552 — The Debug panel lives in the bottom dock; breakpoints live in the gutter's icon column

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 · **Related:** ADRs 0453 (toolbar), 0467 (bottom dock), 0533, C-18, C-19

## Context
The ticket asks for a DEBUG view, IntelliJ-style, in the bottom dock or a side panel.
It also asks for gutter breakpoints that show verified, moved, unverified and pending
states, and for a right-click breakpoint editor. C-18 (macro viewer) is taking a side
panel at the same time, and C-19 is taking the editor context menu and Shift+F6.

## Research
- **IntelliJ** puts the Debug tool window at the bottom. It shows Frames on the left
  (with a thread selector), then Variables, then Watches. Library frames are folded
  ("Hide frames from libraries"). Its toolbar runs along the top of the window.
- **Xcode** puts the debug area at the bottom (variables, then console) and the threads
  and stack in the left navigator.
- **VS Code** uses the side bar: Variables, Watch, Call Stack and Breakpoints stacked
  vertically.
- An Elixir stop is wide rather than tall. Variables such as `conn` are long one-line
  previews, and the non-stop process list grows sideways. The bottom dock is full width,
  already holds Problems, Run, Console and Terminal, and keeps the editor's code width
  while stepping.
- gpui-component's editor draws one gutter icon column (`LineDecoration::with_gutter_icon`),
  already used by test markers (C-04) and diagnostics. A second column would mean
  changing the vendored editor.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Bottom dock tab "Debug", three columns (Paused Processes · Call Stack · tabs)** | `uniform_list` per column; nothing renders off screen | Next to Console; opens on the first stop | IntelliJ's layout; code width kept | — |
| B. Side panel | Same | Fights C-18 for the side | Long previews cut | Merge conflicts |
| C. A floating window | Same | Loses the dock's shortcuts | Unusual on all three OSes | — |

Gutter:

| Option | 1 | 2 | 3 | Risks |
|---|---|---|---|---|
| **A. The one icon column; debug marks rank above test marks, which rank above diagnostics** | No per-frame allocation | Clicking line numbers or the icon column toggles | One clean column | A test marker on a breakpoint row is hidden (the breakpoint wins) |
| B. A second column | — | Vendored editor change | Wider gutter | Upstream drift |

## Decision
- **Panel: A.** A "Debug" tab sits between Console and Terminal. Its badge shows the
  paused count, and a live dot shows when attached.
- **Panel toolbar:** Continue, Pause, Step Over/Into/Out, Run to Cursor, Stop, Detach and
  Remove All Breakpoints. The status text reads "Attached · OTP 29 · 2 paused ·
  3 breakpoints".
- **Columns:**
  - Paused Processes: name or initial call, reason, time paused, and a dot for unseen.
  - Call Stack: project frames emphasised. Dependency and OTP runs fold into one
    "n library frames" row. Generated frames are badged.
  - Tabs: Variables, Watches, Mailbox, Callers, History and Breakpoints. Their features
    come from ADR 0550. Below them sits the evaluate console, disabled until DBG-05.
- The panel opens on the first stop and on Debug.
- When not debugging, the empty states tell the user what to do: Debug the App, Trust
  Folder…, Open Toolchain…, Restart with Debugger, or Attach Again.
- **Gutter: A.**
  - Elixir tabs always have the icon column, so it does not appear and disappear.
  - A click on a line number, or on an icon that is not a test marker, toggles a
    breakpoint. The module comes from the tab's own parse (`ide_debug::locate`), so nothing
    waits.
  - The glyphs are drawn for Iridis (`iridis/*.svg`): a filled dot for verified, a hollow
    dot for unverified, a dashed ring for pending, a dot with an arrow for moved plus a
    target mark on the line it moved to, an arrow for the execution line, and a small dot
    for other processes paused on that line.
  - The tooltip on hover gives the state and its reason (`present::unverified_reason`).
- **Breakpoint editor:** right-click on the gutter opens a popover with Condition, Log
  Message and Hit Count fields. They are disabled until the engine reports `conditions`,
  `log_points` and `hit_counts`. The popover also has Remove/Add Breakpoint and Done.
  It is not the editor context menu, which is C-19's.
- **Limit:** breakpoints stay on their line number while the file is edited; following
  edits waits for a later DBG ticket. A breakpoint on a line that moved is re-resolved on
  the next compile (`modules_changed`) and shows as moved or unverified.

## How to overrule
Pick B. `DebugPanel` is a plain entity, so it can sit in any container. `Bottom::Debug`
and `debug_tab_state` are the only dock glue.
