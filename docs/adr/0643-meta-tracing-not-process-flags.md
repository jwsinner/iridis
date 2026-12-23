# 0643 — Call traces use meta patterns, not the `call` flag on every process (that cost every request ~0.25 ms, traced or not)

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** ADRs 0642, 0645

## Context
The request p50 overhead while tracing must stay within the proposed `trace.overhead`
budget. The first version of the `calls` kind set the `call` trace flag on all processes
(`trace:process(S, all, true, [call, …])`) and a local pattern on the traced function. It
measured **1.13× (+568 µs p50)** on `GET /products`, well over what a 50-call trace should
cost.

## Research
These were measured on the gated `live_elixir` suite (OTP 29.2, load ~8–10).
- **The copied term (ruled out).** `index/2`'s `conn` is about 520 words (3 KB). A
  preview of 80 bytes instead of 480 changed nothing.
- **A pattern on a function nobody calls** cost the same +0.25 ms per request. The cost
  was the process flag, not the traced calls. With `call` set on every process, each
  process the request touches is a traced process, and every function call checks the
  pattern table. Cowboy spawns a process per connection and request handling touches
  several, so the flag lands on all of them.
- **Meta tracing** (`trace:function(S, MFA, MatchSpec, [meta])`) traces calls of that
  function from *any* process, with no process flag. The match spec can carry
  `exception_trace` and a `{message, …}` tag with `caller_line`. This was verified on
  OTP 27 and 29: the meta tracer gets `{trace_ts, Pid, call, {M,F,Args}, {Id, Caller}, Ts}`
  plus `return_from` / `exception_from`.

## Decision
- **Meta patterns only**, no `trace:process` at all. The match spec is:

  ```erlang
  [{'_', [], [{exception_trace}, {message, {{Id, {caller_line}}}}]}]
  ```

  Calls only (no `exception_trace`) for tail loops.
- **Timestamps** come from the session's `monotonic_timestamp`.

The result (10 interleaved rounds of 100 requests, untraced, then traced with a 1,000-call
trace) was within noise:
- OTP 29.2 / Elixir 1.20: **0.962–1.073×**;
- OTP 27.3 / Elixir 1.19: **1.019×** (+84 µs, range 0.94–1.05).

## Alternatives considered
- **Process flags only on new processes** (`new_processes`): rejected. Every request
  is a new process, so it would cost the same.
- **The `call` flag on the processes that already called the function**: rejected,
  because the first call in each new process would be missed.
- **Sampling** (trace one call in K): rejected. The acceptance test wants every call of
  50 requests.

## Consequences
- A trace costs the traced calls only. An idle trace costs nothing.
- DBG-07's history keeps its process flags. It is per process by design, and opt-in.
