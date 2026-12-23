# 0918 — The gated `running_app_elixir` suite: a real `mix phx.server`, real `curl`, real reloads

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0910, 0914, 0916

## Context
The acceptance is end to end: start the `phoenix` fixture from the IDE, set a breakpoint,
`curl` stops; edit the controller, reload by a request, the breakpoint is still armed.
GPUI cannot run in the gated suites, so the test must drive the same code the UI drives.

## Decision
`crates/ide-debug/tests/running_app_elixir.rs` (ignored by default, `IRIDIS_ELIXIR_TESTS=1`,
`HEX_OFFLINE=1`, local Hex cache only):

- builds the launch with `debug_launch::plan/apply` exactly as `RuntimeService` does
  (asserting `ERL_AFLAGS` becomes `+D <the user's flags>`), starts it with
  `RuntimeRun::start` (the runtime helper), waits for the helper and HTTP 200;
- serves requests with nothing attached, then attaches a `DebugSession` to the same
  connection (`bind`, as `bind_running` does), checks the OS pid is unchanged;
- breakpoint in `ProductController.index/2`, `/usr/bin/curl` stops, resume, 200;
- edits the controller (same line count), the next request triggers Phoenix's code
  reloader; that request stops at the same, still verified, line and returns the new
  body; then IEx `recompile()` through the helper's evaluate, the next request stops;
- `debug.idle_overhead` (ADR 0916);
- without `+D` (OTP 28 cell, or the setting off on 29): the app runs, the helper reports no
  `CAP_DEBUG`, the session reports `Unavailable`.

## Alternatives
- **Drive the IDE binary under Xvfb.** Used for screenshots only: slower, flakier, and
  timings would include rendering.
- **Mock the reloader.** Rejected: the point was to find what Mix 1.20 really does (it
  does not load at definition; ADR 0914).

## Consequences
- Runs in ~25 s on OTP 29.2 / Elixir 1.20.5 and ~10 s on the OTP 28 cell.

## How to overrule
Change or drop the suite; the unit tests of `debug_launch` stay.
