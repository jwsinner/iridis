# 0644 — Trace entries reach the host by long-polled TRACE_READ (revision, wait ≤ 10 s, 20 ms coalescing), not by events

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** ADRs 0530 (debug lane), 0640, 0642

## Context
The Calls panel shows calls as they happen. The helper could push them as events
(0x0460–0x046F are reserved for C-20) or the host could read them.

## Research
- **Events** on this channel:
  - Events 0x0401–0x04FF go to the debugger's lossless lane (ADR 0530); `ide-debug`
    consumes it on its own thread, and only while a debug session exists.
  - Other events go through the session's incoming queue, with its drop policy.
  - A new class of live events would need a new lane, or would be dropped under load.
    Calls arrive exactly when the app is busy.
- **Polling on a timer** costs wake-ups while nothing happens (a 30 s trace of an idle
  function). It is late by up to its period, too.
- **A long poll** (read after revision R, wait up to W) answers at once when entries
  changed, and otherwise as soon as some change. The request worker blocks in the
  helper, not on the host's UI thread. Requests already have deadlines and CANCEL.
- **A burst** of 100 calls in 10 ms would answer 100 reads without coalescing.

## Decision
1. **TRACE_READ `id`, `after`, `limit` (200), `wait` (≤ 10 s):**
   - The answer is the entries whose revision is greater than `after`, oldest change
     first (a `gb_trees` log by revision), plus the trace's summary.
   - With none and the trace running, the read is parked in the engine until a change.
   - Parked readers are answered together, at most once per 20 ms burst (`COALESCE_MS`).
   - `more` says a full page was cut: read again at once.
2. **The host's reader is a thread per trace** (`iridis-trace-read`, at most four):
   - It loops `trace_read(after = last rev, wait = 5 s)` and blocks in
     `PendingReply::wait`, not on a timer.
   - It hands each page to the UI through a bounded channel of 4.
   - It ends when a page says stopped with nothing more, when the VM goes away, or when
     the trace is dropped (the channel closes).
3. **The UI folds pages** into `CallLog::apply`:
   - a binary search by call number, a return replacing its call's entry;
   - then one notify, so the Calls panel and the gutter popover redraw once per page.

The gated `trace_calls_in_the_running_app` test prints how many reads 50 calls took
(see `docs/perf/c-20-eval-trace.md`).

## Alternatives considered
- **Events 0x0460–0x046F.** Rejected for now: no lane would deliver them losslessly
  without a new host queue, and the long poll's latency (≤ 20 ms after a burst) is below
  what a person reading a call table notices. The range stays reserved.
- **A timer poll on the UI executor** (as the inspector does for one reply). Rejected:
  it wakes up for nothing during long traces.

## Consequences
- An idle trace costs one parked request in the helper and one blocked thread on the
  host.
