# 0761 — The merged trace module, reviewed as one design: each session (and each engine) clears only what it set; events are routed by their shape

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-14, under spec §13.0 · **Tickets:** DBG-14 · **Related:** ADRs 0603, 0606, 0607, 0642, 0643, 0651, 0760

## Context
`iridis_dbg_trace.erl` now holds three features: DBG-07's history and raise notices,
DBG-13's `on_load` raise pattern, and C-20's `calls` kind. Git merged them without a
conflict. The VM can also run two engines side by side: the debugger's
(`iridis_dbg_trace`) and C-20's (`iridis_live_trace`, owned by the helper connection).
The watcher (`iridis_dbg_watch`) has its own session and the holds. The ticket asks for
the raise, calls and hold paths to be read as one design. Sessions must not clear each
other's patterns, and stopping one must not release or keep another's holds.

## Research: what each part sets and what clears it

| Part | Session | Sets | Cleared by | Its events |
|---|---|---|---|---|
| History (debugger engine) | `iridis_dbg_history` | `call` + `monotonic_timestamp` on recorded pids; `exception_trace` on project modules | `maybe_close` (session destroyed with the last pid) | `{trace_ts, P, call \| return_from \| exception_from, …, Integer}` |
| Raise notices (debugger engine) | `iridis_dbg_raise` | `call, arity` on all processes but the recorder; `on_load` and narrowed patterns | `raise_off` (session destroyed) | `{trace, P, return_from \| exception_from, …}` (no timestamp) |
| Call traces (C-20 engine) | `iridis_calls`, one per trace | meta patterns on the traced functions | `calls_finish` (session destroyed) | `{trace_ts, P, call, …, {Id, Caller}, {Mega, Sec, Micro}}`, returns with `{Mega, Sec, Micro}` |
| Watcher | `iridis_dbg_watch` | `receive` on paused servers; `call, arity` on scope targets; callback patterns | `{resumed}`, `{targets}`, its exit | `{trace, …}` to the watcher only |
| Crash events (debugger engine) | none: a logger handler, `iridis_dbg_crash` (VM-wide) | the handler | `crash_off` | messages from the crashing process |
| User's `:dbg` | the legacy session | theirs | theirs | theirs |

- **Patterns.** Every `trace:function/4` and `trace:process/4` call in the helper names
  its own session. No legacy `erlang:trace/3` or `erlang:trace_pattern/3` call remains.
  The `on_load` pattern is the raise session's own. Destroying a session removes only its
  own flags and patterns. No change was needed.
- **Holds.** Only the watcher suspends callers for a hold. `iridis_dbg_step` and
  `iridis_dbg_vars` also suspend a process, for the length of a stack read, and that
  nests. No trace session's start or stop suspends or resumes anything. A hold ends only
  through the watcher: on the reply (ADR 0760), on Release, after 30 s, or when the
  watcher exits. No change was needed beyond ADR 0760.
- **Finding 1: the crash handler.** The handler is VM-wide (one logger handler ID). Every
  engine's `shutdown/1` called `crash_off/1`, and that removed the handler. So C-20's
  engine stopping, which never installs it, took the debugger's crash events with it.
  Checked with a scratch module (OTP 29.2): start both engines, turn crash events on in
  the debugger's, stop C-20's. With main's code the handler was gone; now it stays.
- **Finding 2: routing returns.** A `return_from` or `exception_from` went to the call
  traces when its pid had an awaited call, otherwise to the history. Inside
  `calls_return/5`, a mismatch fell back to the history. In an engine running both kinds,
  a history return could pop a call trace's frame when the functions matched, and a late
  call-trace return could enter the history. Today each engine runs only one of the two,
  so no user saw this. But the engine's API (ADR 0603) promises that the kinds coexist.
  The two kinds' messages differ by timestamp. Verified on OTP 29.2: meta events carry
  `{Mega, Sec, Micro}`, and `monotonic_timestamp` events carry an integer.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Ownership checks at the two shared points (crash handler, event routing); everything else stays per session** | One `logger:get_handler_config/1` on stop; one guard per event | Features cannot undo each other; the API's promise holds | — | — |
| B. One trace engine process per VM, shared by the debugger and C-20 | Same | One owner for the handler, but C-20 would depend on the debugger agent's life (ADR 0642 chose its own engine so it runs without `+D`) | — | Larger change to merged code |
| C. Leave it; document that engines must not share a VM | — | C-20 and the debugger always share the app's VM | — | The crash-event loss stays |

## Decision
**A.**
- `iridis_dbg_crash:remove/1` takes the tracer and removes the handler only if that
  tracer installed it. An engine calls `crash_off/1` on shutdown only when its crash
  events are on.
- `handle/2` routes `trace_ts` events by shape. A tuple timestamp goes to the call traces.
  An integer goes to the history. A call-trace return with no awaited call is dropped,
  not given to the history.
- The new gated test (`beam_elixir::call_trace_beside_held_callers`) runs the parts
  together: raise notices on (the all-process `call` flag and `on_load`), two call traces,
  a message-scoped breakpoint and a hold. It stops one trace during the hold (the callers
  stay held), lets the hold end on the replies, checks the other trace's returns, then
  stops it and checks that a raise notice still arrives.

## Consequences
- Stopping C-20's engine (its connection closing) no longer turns off the debugger's
  crash events.
- One engine can run history and call traces at once without mixing their returns.
- The new test's last check exposed a fault inside the raise session itself: narrowing a
  freshly loaded module left its raising functions untraced for one `trace:function`
  call. That is ADR 0764.

## How to overrule
Revert `remove/1` to remove unconditionally and route `return_from` by stacks again.
Accepting C is the same as reverting.
