# 0563 — Steps across processes: a one-shot follow, "continued in process X"

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-04, under spec §13.0 · **Tickets:** DBG-04 · **Related:** ADRs 0560, 0562

## Context
In Elixir, a step into `GenServer.call(Counter, …)`, `Agent.get(store, fn … end)` or
`Task.async(fn … end)` should continue where the work actually runs: in another process.
Process-scoped temporary lines (ADR 0560) cannot express that. The other process must stop
too, but only when it works for the stepping process. A GenServer serving another caller
at the same moment must not be stopped.

## Decision
- **Follow record.** A step into also starts a follow. A follow is one-shot, per stepping
  process, and has a lifetime of `FOLLOW_MS` (5 s). It holds the target lines: the
  GenServer's `handle_call/3` family, the families of funs passed on the line, and the
  current family's lifted funs. Those lines are reference-counted like a step's
  (ADR 0561).
- **Who stops.** A process P that is not stepping and hits a follow line stops only if it
  works for the stepping process S. That means either:
  - S is in P's `'$callers'` (tasks, `Task.Supervisor` children); or
  - one of P's stack slots holds `{S, _}`, which is `gen`'s `From` of S's call (a
    GenServer or an Agent handling S's request). The stack read is bounded and suspended,
    like every other read.

  Other processes are filtered and resumed at once.
- **What the IDE sees.**
  - STEP_CONTINUED `#{pid => S, to => P, mfa, line}`.
  - Then STOPPED for P, with `reason => step` and `step => #{kind => into, from => S}`.
  - S keeps running its own step. It usually waits for the reply, then stops at its own
    next line. A Task's caller is not blocked, so it may stop before P.
  - The host model marks S's stepping entry `continued_in = P` ("continued in process X").
- **One-shot.** The first matching process ends the follow. A follow that sees no match
  expires after 5 s, or ends when S's step ends.

## Consequences
- The gated test checks a `GenServer.call` into a project GenServer, a fun an Agent runs,
  and a Task's fun (the task exits while it is stepping). HTTP requests are answered while
  those processes are paused.
- Follow lines cost a pid filter per hit by unrelated processes while the follow lasts, at
  most 5 s.
- `GenServer.cast`, `send` and PubSub are not followed: there is no caller relation to
  check. That could be a later "break in receiver" feature.

## How to overrule
Lengthen or shorten `FOLLOW_MS`. Add `send`/`cast` following by tagging messages, which
needs a tracer and has a cost. Keep the works-for check.
