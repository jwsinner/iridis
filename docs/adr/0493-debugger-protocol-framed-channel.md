# 0493 — Debugger protocol: DEBUG methods and events on the framed channel, not DAP

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-01, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-03, DBG-11

## Context
The IDE already talks to the user's VM through the runtime helper over the framed channel:
`{packet,4}`, a 16-byte header, ETF payloads and backpressure (ADRs 0060–0062, 0100–0106).
The debugger needs:

- requests: set/clear/verify breakpoints, step, continue, frames, variables, eval, mailbox;
- events pushed by the VM: stops, process exits, breakpoint resolution changes;
- per-process concurrency (non-stop).

The alternative is the Debug Adapter Protocol (DAP), which `edb` speaks.

## Alternatives

**A. DEBUG methods and events on the existing helper connection** (ETF, a new method range,
capability bit, additive schema versioning per ADR 0104):

- **Performance:**
  - The spike's ETF socket hop is in the 0.20–0.23 ms hit → client median.
  - No extra process or JSON.
  - Stop events carry the top frame's variables, so the first paint needs no round trip.
  - The channel blocks rather than drops by default, which is right for stops.
- **Developer experience:**
  - One connection, one trust and token path, one reconnect story.
  - Process-level events match non-stop.
- **UI polish:** the UI draws what the model holds; there are no DAP thread or scope
  workarounds.
- **Other risks:**
  - We define the schema (the docs/protocol pattern exists).
  - Stop events must not wait behind a slow helper answer (see the decision).

**B. DAP between the IDE and an adapter in the VM or beside it:**

- **Performance:**
  - JSON with Content-Length framing, and a second socket or process.
  - Variables cost one round trip per scope or reference.
  - DAP's `stopped`/`threads` model needs a `threads` round trip.
- **Developer experience:**
  - Reuse by other editors.
  - Non-stop is partly expressible (`allThreadsStopped: false`), but mailboxes, callers and
    process scope are custom events anyway.
- **UI polish:** DAP-shaped UI.
- **Other risks:** a second protocol stack in Rust (a DAP client) and in Erlang.

**C. A separate debugger connection** (same framing, its own socket):

- **Performance:** isolates stop events from helper traffic.
- **Developer experience:** a second token and handshake, and a second reconnect path.
- **UI polish:** —
- **Other risks:** more moving parts.

## Decision
**A.**

**Shape.**

- Debug methods get their own code range in the helper protocol, and a capability bit set
  only when the debug modules are loaded and OTP ≥ 29.
- Requests are handled by the long-lived debugger process (`iridis_dbg`, the registered
  `erl_debugger`) through the helper's connection process. They are not handled in
  per-request workers, because breakpoint state lives in one process.
- **Events:** `STOPPED`, `RESUMED`, `PROCESS_EXITED` (a paused or stepping pid died),
  `BREAKPOINT_RESOLVED` (line moved or unverified) and `INSTRUMENT_PENDING` (old code still
  running).

**Stop events are never dropped.**

- They use the channel's blocking mode (ADR 0062).
- The writer gives queued debug events priority over bulk answers, so a large PROCESSES
  answer cannot hold back a stop. DBG-03 tests a stop arriving during a 2 MiB answer.

**The stop payload** is bounded, ETF:

- pid, MFA, line, reason;
- `t_hit`, so the IDE can report break-to-UI latency;
- frames: MFA, line and source path for each; Elixir-named variable previews for the top
  frame, and previews for the others on request;
- the paused pid's mailbox length.

Values beyond previews are fetched by path through the E-03 `TermView` paths, with masking.

**Out of scope for alpha: a DAP adapter.** A DAP adapter for other editors, translating DAP
to this protocol in the IDE, could come later. It is not alpha scope.

**Remote nodes (DBG-11)** use the same protocol through the helper on that node (E-05
attach), not DAP.

## Consequences
- `docs/protocol/` gains a debug section in DBG-03, with method codes, ETF schemas and
  versioning.
- `ide-debug` (new, hot) owns the session model and decoding; `ide-runtime` owns the
  connection.
- The spike's client (`dbgctl.erl`) is the reference for the event contents.
