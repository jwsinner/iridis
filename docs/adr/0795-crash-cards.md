# 0795 — A crash card: one entry for a GenServer crash, with supervisor reports attached

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0791, ADR 0793, E-01 runtime view

## Context
"GenServer X terminating" is followed by the reason, the stack, `Last message`, `State`
and the client's stack, and with SASL by "Child X of Supervisor Y terminated/started"
and "Process X terminating" reports. The ticket wants one card with process and name,
reason, last message, state (folded), stack, module and process links, and "restarted 3
times".

## Decision
- A `Kind::Crash` entry: behaviour and process from the first line, the reason as an
  `ErrorInfo` (shown as the head's second half and a `Reason` row), frames folded as in
  ADR 0792, `Last message` and `State` as term rows (ADR 0793), the client's stack after
  its `Client … is alive` line.
- Supervisor and SASL process reports within 64 entries that name the same process are
  attached to the card (`attached`, hidden from the list) and counted: "restarted 3×".
  A later crash of the same process says "crash 2 of Shop.Cart".
- Links: the first project frame (module and line) and, when a run is attached and the
  process has a registered name, Show Process, which opens the RUNTIME view's process table
  searched for that name (the restarted process, if alive, is there).

## Alternatives considered
- **Keep SASL reports as separate rows.** Rejected: they are the flood the ticket is about.
- **Ask the VM whether the PID is alive.** Rejected for now: the crashed PID is dead by
  definition; the registered name finds the restarted process without a request.

## Why
One card answers "what crashed, why, with what state, and did it come back".
