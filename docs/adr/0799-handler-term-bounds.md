# 0799 — Crash terms from the handler are bounded and masked in the VM

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0797, DBG-07 (`iridis_helper_term:bound/2`)

## Context
A GenServer state can be megabytes. The handler runs in the logging process (the crashing
GenServer's supervisor path), so it must be cheap and must not leak secrets.

## Decision
- For `gen_server` terminate reports the record carries the state and last message as
  terms bounded by `iridis_helper_term:bound/2` with depth 8, 100 elements, 1,024-byte
  binaries and a 256 KiB budget, with DBG-07's masking on. Cuts are marked as in the
  inspector. Other reports carry no terms.
- The host decodes them into `TermPart`s; they are shown instead of the parsed text when
  present (ADR 0793).

## Alternatives considered
- **Unbounded terms.** Rejected: a huge state would stall the logging process and the
  channel.
- **No terms, text only.** Rejected: Logger's own `inspect` limits differ by version and
  are cut without markers; the helper's terms say exactly what was cut.

## Why
Bounded work in the logging process, same masking as the debugger.
