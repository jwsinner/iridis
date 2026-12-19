# 0495 — Debugger epic refined into DBG-02…DBG-12

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-01, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-00, DBG-01

## Context
DBG-00's "Order" listed areas, not tickets. With the engine (0491), instrumentation and
mapping (0492), protocol (0493) and budgets (0494) decided, the epic can be split into
`ready` tickets in the Phase C/D/E format, as ADRs 0250 and 0290 did for Phases D and E.

## Alternatives

**A. Split by layer, then by feature:**

- the agent core;
- protocol and session;
- stepping;
- variables and evaluation;
- Elixir line fidelity;
- BEAM-only features;
- tests;
- the running app;
- the UI;
- remote nodes;
- a later `:int` fallback.

| Criterion | Assessment |
|---|---|
| 1. Performance | Budgets attach to the layer that owns them. |
| 2. Developer experience | Each ticket ends with a testable slice. Stepping, variables and fidelity can run in parallel after the protocol. |
| 3. UI polish | The UI can start on recorded events after DBG-03. |

**B. Vertical slices** (each feature through every layer at once):

| Criterion | Assessment |
|---|---|
| 1. Performance | The protocol churns in every slice. |
| 2. Developer experience | Slices conflict in `helper/` and `ide-debug`. |
| 3. UI polish | — |

**C. One big ticket:**

| Criterion | Assessment |
|---|---|
| 1. Performance | — |
| 2. Developer experience | Unreviewable. |
| 3. UI polish | — |

## Decision
**A.** The tickets are written into `docs/spec/tickets.md` under DBG-00.

**Order:** DBG-02 → DBG-03 → {DBG-04, DBG-05, DBG-06} → DBG-07 → {DBG-08, DBG-09} → DBG-11.

- DBG-10 (UI) starts after DBG-03 on recorded events and finishes after DBG-07.
- DBG-12 (`:int` for OTP 27/28) is `later`.

**Alpha scope:** DBG-02–DBG-11.

| Ticket | Scope | Budget it owns |
|---|---|---|
| DBG-02 | Agent core in `helper/`: register, instrument on demand and restore, line breakpoints with resolution, stops, frames and Elixir variables, continue, process scope, OTP 29 gate | `debug.instrument` |
| DBG-03 | DEBUG protocol and the `ide-debug` session (hot): schemas, never-dropped stops, paused-process model, breakpoint store by file | `debug.break`, `debug.step` (gated test) |
| DBG-04 | Stepping: over, into, out, run to cursor; exceptions; across processes (GenServer, Agent funs) | — |
| DBG-05 | Variables, evaluate in frame, watches; conditional, hit-count and log breakpoints | — |
| DBG-06 | Elixir line fidelity: one-line funs, pipeline stages with values, clause heads, generated code | — |
| DBG-07 | BEAM-only: mailbox, callers about to time out, scoped breakpoints, break on raise and on crash, call history | — |
| DBG-08 | Debug one test from the gutter and tree | — |
| DBG-09 | Debug the running app (warm VM, Phoenix) without a restart; `+D` on IDE launches | `debug.idle_overhead` |
| DBG-10 | Debugger UI; perf-e2e scenario for `debug.break` and `debug.step` | — |
| DBG-11 | Attach to remote and distributed nodes (E-05) | — |
| DBG-12 | `:int` fallback for OTP 27/28 (`later`) | — |

## Consequences
- DBG-02 is the next ticket in the queue, replacing DBG-01's place ahead of C-17.
- New crate `ide-debug`. Listing it in `perf/hot-crates.toml` is proposed by DBG-03 (exact
  text there), since that file is protected.
