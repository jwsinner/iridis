# 0600 — BEAM-only debugging: protocol range, modules and features

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0526, 0550, 0601–0609

## Context
DBG-07 adds what only the BEAM has: mailboxes, callers waiting in `GenServer.call`,
breakpoints scoped to a GenServer handling one message, break on raise, crash events and
a call history. The agent (`iridis_dbg`) is non-stop and already large. It must keep
answering hits in microseconds while these parts read mailboxes, trace processes and
render previews. DBG-08 runs in parallel and owns `0x0340`–`0x034F` / `0x0440`–`0x044F`.

## Decision
- **Numbers.** Methods `0x0320`–`0x0326` (MAILBOX, CALLERS, HOLD_CALLERS, BEAM_OPTIONS,
  HISTORY_START, HISTORY_STOP, HISTORY) and events `0x0420`–`0x0422` (RAISED, CRASHED,
  HISTORY_STOPPED). The rest of `0x0320`–`0x032F` / `0x0420`–`0x042F` is kept for these
  parts. Message scopes reuse BREAKPOINT_SET (`0x0302`) with a new scope shape.
- **Modules** (all OTP-only, compiled with OTP 27, loaded on 27/28/29; started only on
  OTP 29 with `+D`):
  - `iridis_dbg_beam`: the agent's glue and the pure functions (previews, patterns, the
    raise-point rewrite, Elixir exception names). The agent calls it at a few hooks:
    start/stop, request, policy, after_request, paused/resumed, sync_raises, raise_site,
    frames.
  - `iridis_dbg_watch` (the watcher): callers, holds, which message a GenServer is
    handling. One process with its own trace session.
  - `iridis_dbg_trace` (the recorder): raise notices, crash events, call history. Its
    own trace sessions, low priority, a small API (ADR 0603).
  - `iridis_dbg_crash`: the logger handler behind crash events.
  - `iridis_dbg_channel_beam`: decoding and encoding for the numbers above. The DBG-03
    channel hands it every method, result and event it does not know.
- **Features** (ADR 0550): `mailbox`, `callers`, `hold_callers`, `message_scope`,
  `break_on_raise`, `crash_events`, `call_history`. `ide-debug::features` has 23 now.
  The UI enables, greys or hides each control from them.
- **No atoms from the host.** Registered names, pattern atoms and module names are
  compared as text. The helper's forbidden-import test still passes.
- **Errors.** `beam_unavailable` (the watcher or the recorder is not running) maps to
  FAILED. It is not called `unavailable`, which DBG-05 uses for VALUE. `raise_stop` maps
  to FAILED and `too_many` to BAD_REQUEST.

## Alternatives
- **Everything in the agent.** Rejected: mailbox copies, trace messages and preview
  rendering would queue ahead of hits, and the agent's tail latency is the debugger's
  latency.
- **A second channel or protocol.** Rejected: the attach, the trust gate and the host
  session are the same. A second link doubles failure modes for no gain.
- **Reusing DBG-03's numbers (`0x030x`).** Rejected: DBG-05 and DBG-08 are adding methods
  at the same time, and a separate range keeps merges trivial.

## Consequences
- The agent changed in a few places only: FEATURES, a `beam` field, the raise-point
  macros, one request clause, and the raise stop.
- If the watcher or the recorder dies, only its features fail (`beam_unavailable`).
  Breakpoints and steps go on.
