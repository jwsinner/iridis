# 1250 — Opening another folder, quitting and closing the window ask first while work runs

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch X, under spec §13.0 · **Tickets:** hardening X (ADR 1230's "Not done") · **Amends:** ADR 1230 · **Related:** ADRs 0192, 0415, 0711, 1070, 1180, 1251

## Context
ADR 1230 made Refresh Project ask before it ended running work. The other ways of leaving
a folder still ended the same work without a question:
- **Open Folder** (Ctrl/Cmd+O, the toolbar, the palette), a project found under the folder
  (the outline's "No mix.exs in this folder." links) and **New Project**'s new folder open
  in the same window. Opening ends every terminal tab and stops the run, the test run, the
  debugger and a fetch (`open_folder`).
- **Quit** (Ctrl/Cmd+Q, the macOS menu) and the **window's ×** asked only about unsaved
  files (GPUI's prompt), then ended everything.

The lead classed this as the same data loss as ADR 1230's finding: an IEx session's state,
a long command in a terminal, a running `mix phx.server`, a debug session. "Open Recent"
named in the brief does not exist in Iridis: the command list (`actions.rs`) and the
macOS menu have no recent-folders command (the only "recent" there is Git Log's alias).

How others do it:
- **VS Code.** `terminal.integrated.confirmOnExit` ("Controls whether to confirm when the
  window closes if there are active terminal sessions") is off by default in its settings
  schema (`never`; also `always` and `hasChildProcesses`), and `confirmOnKill` asks before
  killing a terminal with child processes (default: terminals in the editor area). Reloading
  keeps terminals through the pty host (`enablePersistentSessions`). Debug sessions end
  with the window without a question.
- **IntelliJ.** Closing a tool window with a running process asks (System Settings, "When
  closing a tool window with a running process": Terminate, Disconnect or Ask, by default
  Ask: Terminate / Disconnect / Cancel). Closing the project or quitting with running
  processes asks the same; "Confirm before exiting the IDE" is a separate, on-by-default
  question.

Sources: code.visualstudio.com/docs/terminal/advanced, jetbrains.com/help/idea/system-settings.html.

## Decision
1. **One count for every way of leaving.** ADR 1230's count (terminals running a command —
   ADR 1251 widens what counts —, the run or IEx, a test run, the debugger, a fetch) moves
   to `Workspace::live_work` and `count_terminals_then` in `workspace_refresh.rs`, with a
   `Leaving` kind naming the question's subject. Refresh Project, Open Folder, Quit and the
   close button all use it; the terminals are still looked at off the UI thread.
2. **Opening another folder** (Open Folder's picker, the outline's project links, New
   Project's folder) asks with Refresh Project's dialog: "Open Another Folder?",
   "Opening another folder ends 1 terminal and stops the running app.", the detail line,
   **Cancel** and **Open** (danger). With no folder open, or nothing working, it opens at
   once, as before. New Project's Cancel leaves the new project on disk, unopened, with a
   notice saying so.
3. **Quit and the close button fold running work into the unsaved-files question: one
   question, never two in a row.**
   - Nothing unsaved and nothing working: nothing is asked (as before). With no terminal
     open this is decided at once, as before; with terminals the count takes one hop off
     the UI thread (a few milliseconds) and then Iridis closes.
   - Unsaved files only: GPUI's prompt, unchanged (the platform's sheet on macOS, the task
     dialog on Windows).
   - Work running: a gpui-component dialog (GPUI's prompt on Linux is a fallback window the
     journey driver cannot answer, ADR 1230). Title "Quit Iridis?" or "Close Iridis?"; it
     names the unsaved files first if any ("You have 1 unsaved file."), then what ends
     ("Quitting ends 1 terminal and stops the running app.", "Closing Iridis ends …"), the
     detail line and the kept-tabs text of ADR 1180. Buttons: **Cancel** and **Quit** /
     **Close** (danger); with unsaved files **Cancel**, **Don't Save**, **Save All**
     (primary). Save All that fails keeps the window open, as before.
4. **No setting to turn the question off**, for now. It is asked only while something is
   doing work (an idle shell is not), so it is rare, and Refresh Project has none either.
   VS Code's switch exists because it would otherwise ask for every terminal session;
   ours does not. A setting is new behaviour in the hardening window (ADR 0711): listed
   under "Not done" if alpha testers find the question in the way.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Ask while work runs, one question with the unsaved files (chosen)** | A few ms off the UI thread at quit when terminals are open | No silent loss; idle quits are as before | One question naming everything | Two looks for the quit question (native for unsaved only, Iridis's dialog with work running) |
| B. A second question after the unsaved-files one | — | Two questions in a row | Noisy | The brief rules it out |
| C. Move every quit question to Iridis's dialog | — | Testable everywhere | One look | Changes the founder-verified native unsaved-files sheet on macOS and Windows in the hardening window |
| D. Keep terminals and the run across Open Folder (VS Code's pty host) | — | Nothing ends | — | New behaviour (ADR 0711); a kept shell holds the old folder's toolchain and trust |
| E. Ask on every quit with any terminal | — | Trains click-through | Noise | — |
| F. Leave it (main) | — | Loses work | — | Data loss |

## Tests
- `workspace_refresh::tests::every_way_of_leaving_names_itself`;
  `workspace_leave::tests` (the buttons, the unsaved text with kept tabs).
- Journey `leave-asks-first` (Linux under Xvfb): with `sleep 600` in the terminal,
  1. the window's × (a `WM_DELETE_WINDOW` client message sent by the harness, `x11.rs`, as a
     window manager does) asks "Closing Iridis ends 1 terminal."; Cancel keeps the app, the
     tab and the `sleep`;
  2. Open Folder onto another folder (the picker's answer through the `open-folder` driver
     command) asks "Opening another folder ends 1 terminal."; Cancel keeps the folder;
     Open opens the other folder and the `sleep` ends; with nothing running the × then
     closes at once and leaves no process;
  3. with unsaved text too, Ctrl+Q asks once, naming both; Cancel keeps both; the × asks
     once; Save All saves the file and Iridis exits with nothing left;
  4. Ctrl+Q with only the command running: Quit exits with nothing left.
  With main's workspace swapped back in (only the `open-folder` driver command added, calling
  main's `open_folder`), each path failed: the ×, "the quit question: the app exited (exit
  status: 0) while waiting" (Iridis closed and the `sleep` ended); Open Folder alone, "Open
  Folder asks first: not reached within 60 s" (the other folder open at once); Quit with
  unsaved text, "the quit question: not reached within 60 s" (only GPUI's unsaved-files
  prompt, which names no running work and which the driver cannot answer).
- `save-then-quit`, `editor-groups`, `trash-undo` and the other journeys' quits still exit
  without a question (nothing runs at their quit).

## Consequences
- macOS and Windows: the quit question with work running is Iridis's dialog, not the
  system sheet; founder checks in the demo READMEs.
- Not done: a setting to turn the question off; keeping terminals across opening another
  folder; a system shutdown or logout (macOS `applicationShouldTerminate`, Windows
  `WM_QUERYENDSESSION`) still quits without asking, as it did for unsaved files.
