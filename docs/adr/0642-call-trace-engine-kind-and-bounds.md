# 0642 — Call traces: a `calls` kind in DBG-07's trace engine, one session per trace, bounded by calls, time, rate, backlog and preview size; stops by itself

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** ADRs 0603, 0605 (DBG-07 engine and history), 0640, 0643, 0644

## Context
"Trace Calls" on a function records its next calls with arguments, return values or
exceptions, the caller pid, and timing. The acceptance test traces
`ProductController.index/2` during 50 requests. It must show bounded entries and stop by
itself. The brief says to reuse DBG-07's `iridis_dbg_trace`, refactoring it carefully,
with the gated `ide-debug` suites still passing.

## Research
- **The engine** keeps a record `#h` with one trace session per feature: history (per
  process) and raise. It also has rate and backlog guards, and renders previews as
  messages arrive (no terms kept). Its API is asynchronous and owner-based:
  `start/3` with `Agent` and `Owner`, and `{iridis_dbg_reply, Tag, R}` replies.
- **OTP 27 sessions** (`trace:session_create/3`) isolate patterns per session, so a call
  trace cannot disturb the user's `:dbg`, the debugger's history, or another call trace.
  This was verified in an OTP 27 shell: a session pattern with `exception_trace`, plus a
  `{message, {Id, {caller_line}}}` tag, gives `call`, `return_from` and `exception_from`
  with the caller's `{M, F, A, {File, Line}}`.
- **What a runaway trace costs.** Every message is copied into the engine's mailbox. A
  hot function at 50k calls a second fills it in a second. DBG-07 handles this with
  `MAX_RATE` and `MAX_BACKLOG`, checked every N messages.
- **Tail loops.** A return trace on a function that loops by tail calls keeps every
  iteration's frame. DBG-07 already detects these from the beam's code and traces them
  for calls only.

## Decision
1. **A `calls` kind inside the same engine**, new API `calls_start/3`, `calls_stop/3`
   and `calls_read/6`.
   - C-20 starts its own engine instance with `start/4`
     (`#{name => iridis_live_trace}`), owned by the helper connection and not by the
     debug agent. So it runs without `+D` on OTP 27+.
   - The debugger's engine is unchanged; `init/4` became `init/5` with the options.
2. **One trace session per call trace** with meta patterns on the traced functions
   (ADR 0643): a function name with an arity, or every arity of it.
3. **Bounds** (host default, then cap):

   | Bound | Default | Cap |
   |---|---|---|
   | Calls recorded | 100 | 1,000 |
   | Time | 30 s | 300 s |
   | Call rate | 1,000/s | 5,000/s |
   | Preview per argument list or result | 480 B | 480 B |
   | Running call traces | — | 4 |
   | Finished traces kept for reading | — | 8 |
   | Engine backlog (mailbox) | — | 20,000, checked every 256 messages |

4. **It stops by itself:**
   - at the N-th call it stops recording and waits up to 1 s (`DRAIN_MS`) for the
     recorded calls' returns, then removes the patterns;
   - at T, above the rate, or when the backlog is too long, it stops at once;
   - the reason is reported as `calls`, `time`, `rate`, `overload` or `stopped`.

   After the stop no new entries arrive: the acceptance test sends 5 more requests and
   still reads 50.
5. **Entries** (`seq`, `pid`, `mfa`, `args` preview, `caller`, `result`, `us`, `t`)
   follow these rules:
   - They are rendered with `iridis_dbg_vars` bounding and secret masking. A
     `password: "…"` argument shows as `*****`.
   - Each is keyed by call number. A return replaces its call's entry and bumps the
     trace's revision, which the reader polls by (ADR 0644).
   - A call's start time is the trace timestamp in Unix ns (`t`). Its duration comes
     from the call and return timestamps (`us`), never from the host's clock.
6. **Per-process call stacks** pair returns with calls (recursion included). A process
   that dies drops its stack at the next `tick`, and its pending calls stay pending.
   A module reloaded while traced is re-armed at the `tick`.

## Alternatives considered
- **Reuse DBG-07's call history as is** (per process). Rejected: it traces every project
  function of chosen processes. C-20 traces one function in every process.
- **A separate tracer module.** Rejected: the brief says reuse. The engine's guards,
  previews, masking and tail-loop detection are what a call trace needs.
- **`dbg`/`:recon_trace`.** Rejected: `dbg` is the user's (the legacy session), and
  recon is not a dependency of user apps. Neither has sessions, so both would clash
  with the debugger.
- **Unbounded traces until Stop.** Rejected: "stops by itself" is the acceptance
  criterion, and a forgotten trace on a hot path is the classic production incident.

## Consequences
- `ide-debug`'s gated suites run against the refactored engine. Their results are in
  `docs/perf/c-20-eval-trace.md`.
- The defaults (100 calls, 30 s) are what Trace Calls starts with. The acceptance test
  uses 50.
