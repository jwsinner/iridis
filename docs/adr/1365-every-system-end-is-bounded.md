# 1365 — Every system end has the 4 s budget, not only signals

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 4; gap 6) · **Amends:** ADRs 1300 (decision 4), 1330 (decision 3) · **Related:** ADRs 0211, 1333, 1361, 1363, 1366

## Context
ADR 1300 bounds a system end: 4 s after the first signal Iridis exits at once. The budget's
thread was armed only by a signal. The ends that come with none had no bound of Iridis's
own:

- **the display going away** (an X11 logout ends the display before logind's `SIGTERM`):
  GPUI quits by itself;
- **Windows' end of a session** (`WM_ENDSESSION`): GPUI runs its quit hooks inside the
  message;
- **AppKit ending Iridis without asking**, and the gpui-kit driver's own quit (ADR 1334).

Each runs the same keep (ADR 1300's hook), and the keep has waits with no time limit of
their own: the settle of a save in flight (`settle_saves_blocking` runs the save again on
the UI thread, and a save on a stuck network home folder never returns) and a blocking
`send` into the snapshot writer's full queue (ADR 1363). The text is kept first (ADR 1333),
but the process could hang for ever, keeping its recovery folder locked and, at a Linux
logout, leaving logind to `SIGKILL` it after 90 s.

Verified with crash case `display-gone-hung-save` on main's driver build with this batch's
test hook (`IRIDIS_JOURNEY_STALL_END=settle`: the end stalls 20 s after the text is kept,
as a hung save would): **main:** "the exit took 2x s after the display going away (the end
stalls 20 s)", exit 0 only once the stall ended. **Verdict: confirmed** (with the hook; by
reading for a real hung save, which cannot be made without hooks).

## Decision
1. **The budget's thread starts with Iridis** (`system_end::install`, every platform), idle
   until armed, so arming it needs no new thread at the end.
2. **It is armed by whatever starts a system end:** the first signal (exit `128 + signal`,
   as before) or, when none came, the system end's quit hook itself (exit code 1). Armed
   once: a signal and then GPUI's quit start one budget, from the signal.
3. **4 s on every platform.** Windows gives an application a few seconds after
   `WM_ENDSESSION`; Iridis now ends itself within 4 s of it whatever is stuck. Unix exits
   with `_exit`; Windows with `std::process::exit` (no `libc` there; Rust's exit takes no
   lock it could wait on: stdout is flushed with a `try_lock`).
4. **Test hooks** (driver builds only, `journey.rs`): `IRIDIS_JOURNEY_STALL_END=keep|settle`
   stalls the end 20 s before any snapshot (a keep stuck on a hung disk) or after the text
   is kept (a hung save); `IRIDIS_JOURNEY_SLOW_SAVE_MS` holds a save on its thread (ADR
   1361). Release builds compile them to nothing.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One budget thread from the start, armed by any system end (chosen)** | One idle thread (blocked on a channel) | Every end is bounded; the folder is released by the process ending | — | A driven run whose quit hooks take more than 4 s after the driver's quit is cut short (none does: the slowest Quit measured is 0.7 s) |
| B. Bound each wait (a thread per save, `send_timeout`) | More threads at exit | Every wait needs its own bound, and a new one is easy to miss | — | A second writer racing the background save (ADR 1333's option B) |
| C. Budget only on Unix | — | Windows' end of session hangs until Windows kills it | — | Windows may show "Iridis is preventing sign-out" |
| D. Leave it | — | A hung save keeps the process and its recovery folder alive | — | Recovery folder held until logind kills it |

## Tests
- Crash case `display-gone-hung-save` (main with the hook: about 20 s; now 4.1 s, exit 1,
  the next start offers the newest text, nothing torn).
- Crash case `sigterm-hung-keep` (gap 6: the keep itself stalls): exit 143 at 4.1 s, the
  project unchanged, no temporary file, the next start offers the last snapshot written
  before the end, whole. Main with the hook passes this one too (the signal path had the
  budget).
- Crash case `sigint-again-mid-end` (gap 6): Ctrl+C, the end stalled after the keep, Ctrl+C
  again 1.5 s later: exit 130 at once (1.6 s after the first), the newest text offered.
- Windows: xwin clippy; founder steps "Review of the system end (hardening AI)" in
  `docs/demo/README-windows.md`. macOS: `check-macos`; founder steps in `README-macos.md`.
