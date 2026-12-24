# 1230 — Refresh Project asks first while a terminal runs a command or the app, a test run, the debugger or a fetch is running

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch V, under spec §13.0 · **Tickets:** hardening V (ADR 1171's finding 3) · **Related:** ADRs 0192, 0415, 0711, 1084, 1171

## Context
Refresh Project reopens the folder (ADRs 0192 and 1084): the services restart against the
toolchain as it is now, the tree and index are rebuilt, and everything that belonged to the
old open ends. That includes every terminal tab (shells, run configurations, git
commands), the run (`mix phx.server`, `iex -S mix`), a test run, a debugger session and a
dependency fetch. Batch P's soak found that this happened without a question (ADR 1171,
finding 3): a user who refreshes to rescan the tree loses a long-running command, an IEx
session's state or a running server. The lead classed it as data loss for the hardening
window.

How others handle it:
- **VS Code, Reload Window.** Terminals survive a reload: with
  `terminal.integrated.enablePersistentSessions` (on by default) the pty host keeps the
  processes and the reloaded window reconnects to them. Closing a window or killing a
  terminal can ask first (`terminal.integrated.confirmOnExit`, `confirmOnKill` "when they
  have child processes"); debug sessions end with the window.
- **IntelliJ.** Reload All from Disk only resynchronises files and ends nothing. Closing a
  project or the IDE with a running process asks Terminate, Disconnect or Cancel, and the
  terminal asks before it ends a running session; its tabs are restored on reopen.

Keeping terminals alive across the reopen (VS Code's way) was considered and is not taken
in the hardening window: a run configuration's tab holds a job-queue reservation and a
C-10 reload session that the reopen resets, the runtime slot is stopped by the services'
reset, and a kept shell would silently keep the old toolchain's `PATH` after a refresh
made for a toolchain change, which is one of the reasons to refresh (ADR 1084). Each of
those needs new behaviour (ADR 0711). The question is cheap and removes the loss.

## Decision
1. **Refresh Project counts what it would end, then asks only if something is working:**
   - a terminal tab that is doing work: a shell whose terminal has a foreground job other
     than the shell (Unix: `tcgetpgrp` on the pty differs from the shell's process group;
     Windows: the ConPTY job holds a process besides the shell and console hosts), a run
     configuration or git command still running, or a run waiting to start;
   - the folder's run, alive or starting ("the running app", or "the IEx session" for Run
     in IEx);
   - a test run that is not over;
   - a debugger session not already covered by the run or the test run;
   - a dependency fetch.
2. The terminals are looked at off the UI thread (one `tcgetpgrp` each on Unix, one job
   query each on Windows). A shell whose state cannot be read counts as working: asking
   once too often costs less than ending a command without asking.
3. **The question** is a dialog titled "Refresh Project?" (gpui-component's `Dialog`, as
   other Iridis dialogs; GPUI's own prompt on Linux is an unstyled fallback window whose
   buttons the journey driver cannot see). It names everything that ends, idle terminals
   included because they end too: "Refresh Project ends 2 terminals and stops the running
   app." with the detail "1 of them is running a command." and a line on what Refresh
   does. Buttons **Cancel** and **Refresh** (danger). Cancel, Esc or closing the dialog
   changes nothing.
4. **Nothing working: no question**, the folder reopens at once, as before. An idle shell
   still ends (it is restarted when the panel is shown).
5. Opening another folder, quitting and closing the window are unchanged: choosing another
   folder or quitting is the decision to leave this one. Listed under "Not done".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Ask when something works (chosen)** | One syscall per terminal, off the UI thread | No silent loss; an idle refresh is as quick as before | One question, naming what ends | — |
| B. Always ask when any terminal exists | — | A question for idle shells too: people learn to click through it | Noise | Trains the click-through |
| C. Keep terminals and the run across the refresh | — | Nothing ends | — | New behaviour in the window (ADR 0711): reservations, reload sessions, runtime slot, a stale `PATH` after a toolchain refresh |
| D. Rescan the tree without reopening | Cheaper refresh | — | — | Not what Refresh Project is for (services and toolchain, ADR 1084); a second command |
| E. Leave it (main) | — | Loses work | — | Data loss |

## Tests
- `crates/ide-proc/tests/unix.rs::pty_says_when_its_shell_runs_a_command`: an idle `sh -i`
  is not running a command, `sleep 100` is, after Ctrl+C it is idle again, and a bare
  `sleep` as the session's root is not. (Main has no way to tell.)
- `workspace_refresh::tests`: the question names what ends; nothing running means no
  question.
- Journey `new-project`, step "refresh project while the terminal runs a command": with
  `sleep 600` in the terminal, Refresh Project asks "Refresh Project ends 1 terminal.";
  Cancel keeps the tab and the folder; Refresh reopens once and ends the terminal; a
  second Refresh with nothing running reopens without asking. With main's Refresh Project
  swapped back in, the step failed: "Refresh Project asks first: not reached within 60 s",
  the folder reopened at once (a second "opening folder" in the log) and the `sleep`
  ended with the terminal (load 1–10).

## Consequences
- The soak's every-fifth-cycle refresh runs with idle shells and no run, so it is not
  asked (its harness expectation from ADR 1171 stands).
- Not done: keeping terminals across a refresh (C); the same question for Open Folder,
  Open Recent and closing the window while work runs.
