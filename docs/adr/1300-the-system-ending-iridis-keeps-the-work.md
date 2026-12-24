# 1300 — The system ending Iridis keeps the work: signals, and a quit GPUI starts by itself

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AC, under spec §13.0 · **Tickets:** hardening AC (ADR 1280's "Windows and Linux: recorded; not changed") · **Related:** ADRs 0123, 0152, 0211, 1147, 1180, 1242, 1250, 1280, 1283, 1301

## Context
Batches X and AA made every quit the user starts ask first (ADRs 1250, 1280). When the
system ends Iridis nobody can answer, and ADR 1280 recorded what happened then:

- **Linux.** A logout: systemd-logind stops the session scope with `SIGTERM`, then `SIGKILL`
  after `TimeoutStopSec` (90 s by default); under X the display connection usually goes
  first. `kill <pid>` and `docker stop` (`SIGTERM`, `SIGKILL` after 10 s) are the same signal.
  Closing the terminal that started Iridis sends `SIGHUP`, Ctrl+C in it `SIGINT`. Iridis had
  no handler (the default ends it at once), and GPUI 0.1.23 speaks no session protocol.
- **macOS.** A logout asks (ADR 1280); `SIGTERM` (`kill`, launchd at shutdown) was as on
  Linux.
- **Windows.** gpui-fast-windows 0.1.23 (`platform.rs`) answers `WM_QUERYENDSESSION` TRUE on
  its hidden top-level window and, on `WM_ENDSESSION` (wParam TRUE), runs its quit callback
  (`App::shutdown`: every `on_app_quit` hook, in the order they were added) and exits.

What a signal lost, measured with the new crash case `sigterm-mid-edit` on main (a tab with
unsaved text, part of it typed just before; `sleep 600` in a terminal; the app running
under `mix run --no-halt`; Expert; a zoom step waiting for `settings.lock`, which another
holder releases 300 ms after the signal; 21 owned processes):

| What | Main | Why |
|---|---|---|
| The newest keystrokes | **lost**: the next start offers the older snapshot without them | Snapshots are written after a tick with no change (ADR 0123): text typed in the last 1–2 s, or the last 10 s of continuous typing, is in none |
| A file typed in and killed within a second (`sighup-mid-edit`) | **lost**: nothing offered | the same |
| The settings change | **lost** (`ui.font_size` unset) | the settings writer (ADR 1242) was waiting for the lock |
| The session | the last timed write (≤ 1 s old) | — |
| Owned processes (BEAMs, PTYs, Expert) | gone at once | the crash reaper (ADR 0211) |
| Half-written files | none: the project unchanged, no temporary file | every writer goes through a temporary name |
| The display going away (`display-gone-mid-edit`, the X server killed under Iridis) | **lost**: GPUI quits by itself (its X11 event source fails, the event loop ends and runs the quit callback) and nothing kept the text | — |
| The exit | `signal: 15` in 0.1 s | — |

## Decision
1. **Unix: `SIGTERM`, `SIGHUP` and `SIGINT` end Iridis without a question, keeping the work.**
   `main` installs the handlers before the app runs, through `signal-hook` 0.4.6 (MIT or
   Apache-2.0, already in the tree through alacritty_terminal; no new download). The handler
   only sets a flag and writes to signal-hook's self-pipe (async-signal-safe); a thread
   reading the pipe wakes the app through a channel, and the app, on its next turn, marks the
   quit a system end and quits (telling a quit from outside Iridis that waits for its
   answer yes, ADR 1301). A signal that was ignored when Iridis started (`nohup`, a shell's
   background job) stays ignored.
2. **A quit GPUI starts by itself is a system end too.** Every quit Iridis starts goes through
   `system_end::quit` (the twelve `cx.quit()` calls, `quit_app`), which marks it; a unit test
   fails on any other `cx.quit()` in `ide-ui`. So Windows' `WM_ENDSESSION`, the display going
   away at a Linux logout, and AppKit ending Iridis without asking it (no Apple event hook)
   are told apart from Iridis's own quits, the automated runs' included.
3. **The fast part of quitting** runs in the first quit hook (added before any window, so it
   runs before the hooks that stop processes): for every window, the session and the window's
   place are written, a save in flight finishes (`settle_saves_blocking`), and
   `Editors::keep_for_system_end` writes every dirty document's text to its recovery snapshot
   now (`DocStore::snapshot_all`, bounded at 1.5 s) and keeps it: the next start offers it
   (ADR 0152), as after a crash. Clean documents close and their snapshots go; tabs kept
   after a Move to Trash keep their text in `held/` (ADR 1180). The snapshot writer is then
   joined (its deletes done) and an empty instance folder removed; when the snapshots ran out
   of time it is not joined. Settings still queued are written (`settings::flush`, bounded at
   500 ms). Then GPUI's quit goes on and its hooks stop the terminals, the app, Expert and
   test runs, as an ordinary Quit does. Nothing is asked and nothing is shown. Each snapshot
   is still fsynced: there is one per dirty file, written in milliseconds.
4. **Bounded.** A second signal exits at once (`_exit(128 + signal)`; signal-hook's
   conditional shutdown, armed by the first), and so does the signal thread 4 s after the
   first one (a stuck UI thread, a hung disk). The crash reaper then ends whatever Iridis
   owned (ADR 0211). 4 s is well inside Docker's 10 s and logind's 90 s.
5. **An ordinary Quit is unchanged.** Its question, `shut_down` and hooks are as before; the
   system-end hook returns at once for a marked quit with no signal.

### Windows (no GPUI change needed)
`WM_ENDSESSION` reaches Iridis as GPUI's quit, unmarked: the first hook does step 3 inside
that message, before GPUI's `std::process::exit(0)`; the hooks that stop processes run after
it, and if Windows ends Iridis while they wait, the job object ends its processes
(`KILL_ON_JOB_CLOSE`). One gap stays: when `WM_ENDSESSION` arrives while GPUI's app state is
borrowed (Iridis is inside an update at that moment), GPUI posts `WM_QUIT` instead and
Windows may end the process before the hooks run. `SetConsoleCtrlHandler`
(`CTRL_LOGOFF_EVENT`, `CTRL_SHUTDOWN_EVENT`) does not apply: release builds are GUI-subsystem
programs, and services and console programs get those events. Asking first at a sign-out
(answering `WM_QUERYENDSESSION` FALSE with `ShutdownBlockReasonCreate`) still needs a window
procedure GPUI does not expose: not done (asking is new behaviour in the hardening window,
ADR 0711). `ShutdownBlockReasonCreate` alone to show "Iridis is saving" was not added: the
fast part takes milliseconds, Windows shows the reason only for apps still running when it
asks, and it needs the hidden platform window's handle, which GPUI keeps private.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Signals and unmarked GPUI quits keep the work, then the ordinary quit hooks (chosen)** | Nothing until the system ends Iridis; the fast part in ms | Text typed a moment before a logout, `kill` or `docker stop` comes back; settings and the session are written | Nothing shown, nothing asked | A future `cx.quit()` not going through `system_end::quit` would keep its dirty tabs' text: a unit test fails on it |
| B. Hand-written `sigaction` and pipe instead of signal-hook | Same | More unsafe code to keep right (`SA_RESTART`, chaining, the pipe's flags) | — | signal-hook is already built for alacritty |
| C. Do the fast part in the signal handler | — | — | — | Nothing in it is async-signal-safe (allocation, locks, the UI's state) |
| D. Treat only signals (Unix) and `SM_SHUTTINGDOWN` (Windows) as a system end | Same | Windows' documented flag, which cannot be checked here; the display going away is not covered | — | One query per quit |
| E. Ask with a D-Bus inhibitor (logind `Inhibit`) or XSMP | — | Asks at a Linux logout | Matches macOS | New behaviour in the hardening window (ADR 0711); does not cover `kill` or `docker stop` |
| F. Save the dirty files instead of keeping snapshots | — | — | — | Writes the user's files without asking, and can break a build that is running |
| G. Leave it | — | Text typed in the last seconds and settings changes lost at every logout | — | Data loss |

## Tests
- Crash case `sigterm-mid-edit` (Linux under Xvfb, `cargo xtask crash`). **Main:** failed,
  "the app ended by the signal itself (signal: 15 (SIGTERM)); settings.txt lost the zoom step
  (ui.font_size None, was 13); the restored text lacks `# hac typed just before the
  SIGTERM`". Now: exit status 0, settings written, both lines offered and restored, the
  project unchanged, no temporary file, every owned process gone at the exit.
- Crash case `sighup-mid-edit`. **Main:** "the app ended by the signal itself (signal: 1
  (SIGHUP)); the next start offered no unsaved text". Now passes.
- Crash case `display-gone-mid-edit` (the case's own X server killed under Iridis).
  **Main:** "the next start offered no unsaved text". Now passes.
- `system_end::tests::only_a_signal_or_a_quit_iridis_did_not_start_is_a_system_end`,
  `system_end::tests::every_quit_goes_through_system_end`,
  `system_end::unix::tests::a_signal_ignored_at_start_stays_ignored`.
- Every other crash case and journey quits through Iridis's own paths and passes unchanged.
- Windows: `cargo xwin clippy` for ide-ui; founder steps in `docs/demo/README-windows.md`.
  macOS: `cargo xtask check-macos`; founder steps in `docs/demo/README-macos.md`.

## Measurements
Debug driver build under Xvfb, in Docker, paired and alternating main and this branch, three
pairs; load (1-minute) 10–19 from other agents' builds.
- **The fast part** (session, snapshots, settings; the log's "system end: … in N ms"):
  12 ms with nothing waiting (`display-gone-mid-edit`); 301–303 ms in `sigterm-mid-edit`,
  where it waits for the settings lock another holder keeps for 300 ms after the signal.
- **`SIGTERM` to exit** in `sigterm-mid-edit` (21 owned processes; the harness polls every
  100 ms): main 0.10 s in each pair (killed by the signal, the text and the setting lost);
  this branch 0.50 s in each pair (the 0.30 s lock wait included, then the ordinary quit
  hooks). `SIGHUP` to exit with nothing waiting: 0.10–0.20 s.
- **An ordinary Quit is unchanged:** `phoenix-orphans`' Quit with the app and its stubborn
  watchers (16–21 owned processes): main 0.4, 0.4, 0.4 s; this branch 0.5, 0.5, 0.4 s, in
  the same pairs (one 100 ms poll step).

## Upstream
Worth reporting to GPUI (not filed: the GitHub rule is read-only): no hook to answer
`WM_QUERYENDSESSION` or set a shutdown block reason on Windows; no way to tell from
`on_app_quit` why the app quits (the user, the session ending, the display gone); on Linux a
lost display connection ends the event loop with only a log line.
