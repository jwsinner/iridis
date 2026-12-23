# 0915 — Compiles in another OS process: re-armed after the fact (tick and `modules_changed`)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0523, 0914

## Context
The tracer of ADR 0914 sees only compiles that run inside the debugged VM. When another
OS process compiles (a terminal `mix compile`, the IDE's C-08/C-10 compile job, Expert),
Phoenix 1.8's `Phoenix.CodeReloader.MixListener` learns of it over Mix's pub/sub and
purges the changed modules; the next call loads the new `.beam` lazily, uninstrumented.

## Decision
Best effort, as before DBG-09: the IDE's `modules_changed` (sent when its Mix compile
listener reports a compile; C-10) and the agent's 1 s tick re-instrument such modules.
The first request(s) after an external compile may run without the breakpoint. Listed in
Not landed and in the known limitations.

## Alternatives
- **Trace the code server's lazy load.** Rejected for now: a call trace on
  `code_server`/`erlang:load_module` for every module the app loads, to catch a few.
- **Ask Phoenix's listener to notify us first.** Not possible without patching Phoenix.

## Consequences
- In-VM reloads (the request-time reloader and IEx `recompile`) are synchronous; external
  compiles are re-armed within a second.

## How to overrule
Add an `error_handler`-style hook or a load trace in the agent, measured against
`debug.idle_overhead`.
