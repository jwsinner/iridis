# 0982 — Reload badge: saves, compile lines and Mix's notifications are ordered by when each was read, not by when the UI hears of them

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** hardening batch C agent, under spec §13.0 · **Tickets:** C-10 (hardening) · **Related:** ADRs 0470, 0471, 0474

## Context
C-10's follow-up: "a rare badge race under heavy load". The run header's badge goes
*saved · next request* → *reloading…* → *reloaded · 0.2 s*. Under load it could stay on
*saved · next request*, or on *reloading…*, after the app had reloaded the change, until
the next compile.

## Research
`ide_mix::reload::Iteration` took its three inputs in the order the UI thread handled them.
They are produced on three threads:

1. **The save.** The write runs on a background thread. `EditorsEvent::Saved` is emitted
   when the UI thread next runs the task that awaited it, and `iterate_saved` stamped the
   save with `Instant::now()` at that point.
2. **The compile line.** `Compiling 1 file (.ex)` is read by the session's reader thread,
   which stamps it and sends it on the iteration channel.
3. **Mix's notification.** It is read by the listener thread (`mix_events`), which stamps
   it and sends it on the same channel.

Phoenix's code reloader compiles on the first request after the file changes on disk. A
browser's LiveReload sends that request without waiting for the IDE. On a loaded machine
the UI thread can be later than the compile:

- **Notification before the save:** `compiled()` found no pending save. It ignored the
  compile as a boot compile, or showed *reloaded* without a time. The late save then set
  *saved · next request*, which stayed.
- **Notification before the compile line:** the reader thread sent `Compiling` after the
  listener sent the notification. `output()` set *reloading…* after *reloaded*, which
  stayed.

**Reproduced.** Replaying those orders on main's `Iteration`, with the save stamped when
the UI saw it, as main did, leaves *saved · next request* and *reloading…* on the badge
(a throwaway test in a scratch worktree of main). The new
`late_signals_keep_the_badge_right` covers six orders, these two included.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Order by the instants at which each signal was read: the save's write end (read on the writing thread), the compile line's read, the notification's read; keep the session's last own compile** | A few `Instant` compares per event; no new thread, no timer | The badge ends on the right state in every order | No stuck *reloading…* | A compile already running when a save lands, with no compile line seen, is taken to include the save (see Consequences) |
| B. Make *reloading…* and *saved* expire after N seconds | A timer per session | Wrong state for N seconds, then a guess | Flicker | Hides the race |
| C. Route all three through one thread in order | A hop for every save | Still out of order: the threads read at different times | — | Larger change on the save path |
| D. Mix's notification `timestamp` | — | It is whole seconds (`System.os_time(:second)`, Mix's compile start) | — | Too coarse |

## Decision
- **A.**
  - `EditorsEvent::Saved` carries the instant the write ended, read on the writing thread
    (`Instant::now()` after the synchronous save of Save All).
  - `Iteration::saved` takes that instant.
  - `Iteration` keeps `compile: Option<OwnCompile>`, the session VM's latest compile:
    - `started`: the Recompile instant or the `Compiling` line's;
    - `done`: the notification's read;
    - `modules`;
    - `booted`.
  - **A save already in a compile.** A save whose write a noted compile already covers
    is not pending. "Covers" means the compile started at or after the write, or, with no
    start seen, ended after it. When that compile was a reload, the save gives it its
    *after the save* time.
  - **A save not in the compile.** `compiled()` leaves pending a save written after the
    compile started (or ended), and returns the new `Applied::Older`. The badge then stays
    *saved · next request*, which is right: the next request reloads it.
  - **A late compile line.** A `Compiling` line read before the latest notification belongs
    to that compile. It is not a new compile: it only records the start. If that start
    shows a save judged covered (by the end alone) was written after the compile began,
    the save is pending again.
- **Test:** `ide-mix` `reload::tests::late_signals_keep_the_badge_right`, six orders. The
  existing tests pass; one used saves stamped before an earlier compile ended and was
  given real times.

## Consequences
- **Remaining case.** A compile that was already running when the save landed, with no
  `Compiling` line seen (no output tap, or a template-only compile Mix does not announce),
  is taken to include the save. The badge can then say *reloaded* for a change the next
  request loads anyway. This window is the compile's own duration (about 0.1–0.3 s). The
  race it replaces left a wrong badge until the next compile.
- No change on the keystroke path or the open path; `s2f.app.ide` does one more `Instant`
  read per save, on the writing thread.

## How to overrule
Pick B: drop `OwnCompile` and stamp saves on the UI thread again (`iterate_saved`), and add
the timers to `Iteration::status`.
