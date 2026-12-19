# 0605 — Call history: a 1,000-event ring, low priority, overload stop

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0603, 0604, 0606, 0609

## Context
"What did this process do before it got here or crashed?" The ticket asks for a bounded
history, isolated from the user's `:dbg`, of 1,000 events, with its overhead measured.

## Decision
- **Opt-in per process** (HISTORY_START, at most 16 at a time). It traces `call` with
  `monotonic_timestamp` in its own session. Every function of every loaded project
  module is traced with `exception_trace`, so calls, returns and exceptions are recorded.
  Library and OTP functions are not.
- **Tail loops.** Functions that loop by tail calls (found by `analyse/1` on the module's
  code) are traced for calls only. A return trace would keep every iteration's frame
  alive.
- **Excluded:** `module_info/0,1` and `__info__/1`. They were noise in crash histories.
- **Previews as events arrive** (160 bytes, ADR 0604). The ring keeps text, never terms,
  so a recorded process cannot pin large terms in the recorder's heap. It holds 1,000
  events per process, plus the rings of up to 64 processes no longer recorded, so a
  crash can still show its history.
- **Low priority.** A trace message makes the tracer runnable in the traced process's run
  queue, ahead of whoever that process answers next. At normal priority, the previews
  were paid by the caller of the traced GenServer: +10–20 µs per call.
  `process_flag(priority, low)` in the recorder moves that work out of the call's path.
- **Overload stop.** Above 50,000 events a second, or a backlog of 20,000 messages
  (checked every 1,024), recording stops and HISTORY_STOPPED tells the user. A runaway
  loop cannot take the VM's memory.

## Measurements
The gated test: 4,000 `GenServer.call`s, one every 100 µs, history off then on, on the
phoenix fixture. OTP 29.2, release host build.

| Run (load average) | off p50 / p99 | on p50 / p99 | added p50 |
|---|---|---|---|
| normal priority, eager previews (first version) | — | — | +10–20 µs |
| low priority, bounded previews (load 8.8) | 2.7 / 14.6 µs | 6.6 / 16.2 µs | +3.9 µs |
| same (load 10.2) | — | — | +5.3 µs |
| same, after the DBG-05 merge (load 25) | 4.1 / 19.5 µs | 13.2 / 51.8 µs | +9.1 µs |
| same (load 7.9) | 1.2 / 5.4 µs | 6.1 / 26.3 µs | +4.9 µs |
| same (load 2.8) | 1.4 / 6.1 µs | 8.3 / 18.9 µs | +6.9 µs |
| same, full gated suite (load 8.6) | — | — | +6.1 µs (p99 +11.9 µs) |

The raw trace cost with an idle sink is about +2.5 µs. The test asserts +25 µs at p50
at most; ADR 0609 proposes a budget.

## Alternatives
- **Always on for all project processes.** Rejected: +4–9 µs on every project call
  everywhere, for a feature used on one process at a time.
- **Keeping terms and rendering on demand.** Rejected: the ring would pin large terms
  (a `Plug.Conn` per request) and grow memory by orders of magnitude.
- **`:dbg` or `:recon_trace`.** Rejected: they would conflict with the user's own tracing
  (ADR 0603).
- **A dirty-scheduler or NIF recorder.** Rejected: no native code in the helper.

## Consequences
- The UI's History tab records the selected process on demand, and pages from the
  newest.
- Crash events carry the last 200 events of a recorded process (ADR 0606).
