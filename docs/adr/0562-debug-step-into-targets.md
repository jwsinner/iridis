# 0562 — Step into: call targets from the line table and the stopped frame, instrumented on the way

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-04, under spec §13.0 · **Tickets:** DBG-04 · **Related:** ADRs 0522, 0560, 0561, 0563, 0564

## Context
Step into must stop in the function the current line calls, even when that function's
module is not instrumented yet. It must also stop inside a fun held in a variable
(`f.(n)`) and inside the GenServer a `GenServer.call` reaches. A step into must not
instrument the world: OTP modules are never touched (ADR 0523), and dependencies only on
request (ADR 0564).

## Decision
- **Static targets** come from the stopped entry's debug info: the `calls` of the line
  table entry for the top frame. `{M, F, A}` and `{F, A}` (local) are used directly.
- **Dynamic calls** (`calls` holds the variable's name, e.g. `<<"_f@1">>`) read that
  variable from the stopped frame, using the same slot reader as the variables pane, and
  `erlang:fun_info/2`:
  - an external fun gives its `{M, F, A}`;
  - a local fun gives its module and name (any arity).
- **Funs passed as arguments** (`Enum.map(list, &f/1)`, `Agent.get(a, fn … end)`) come
  from the line's references in the module analysis (`iridis_dbg_table:refs_at/2`): local
  and remote captures, and variables holding funs. They become follow targets for other
  processes (ADR 0563). Funs the stepping process itself calls are covered by the family
  lines.
- **GenServer calls.** `GenServer.call/2,3` and `gen_server:call/2,3` with a literal
  registered name or a variable give the server pid. Its callback module comes from
  proc_lib's `'$initial_call'` (`{M, init, 1}`). The server is never called. The target is
  `M:handle_call/3`, as a follow (ADR 0563). `{global, _}` and `{via, _, _}` are not
  followed.
- **Instrumented on the way.** A target module not yet instrumented is instrumented before
  the step resumes, if the step policy allows it (ADR 0564). It then lingers (ADR 0561).
  The STEP answer lists `instrumented`. A module that cannot be instrumented (OTP's own, no
  debug info, stale beam) is skipped, and the step behaves as a step over for that call.
- **Implementation.** The ticket names `edb` (WhatsApp's Erlang debugger, Apache-2.0) for
  the idea of resolving dynamic calls from runtime values. The implementation is our own:
  `erlang:fun_info/2` on the variable's value, the debug-info `calls` and our line table.
  No `edb` code was read into or copied into Iridis, so no NOTICE entry is needed.

## Consequences
- A step into Phoenix's own code needs that package opted in. Otherwise the step goes over
  it and stops at the next project line it reaches (the callbacks a dependency calls back
  into are project code).
- Measured on `phoenix` (release, gated test): step into `Catalog.list_products/0` has
  p50 0.73–1.02 ms and p95 0.85–1.47 ms over three runs (`docs/perf/dbg-04-stepping.md`).
  The first step into a module that was not yet instrumented costs one instrumentation,
  about 10–15 ms on the shop.

## How to overrule
If the line table gains exact call-site columns (DBG-06), step into can choose among
several calls on one line ("step into specific"). The request would gain a `target` key.
