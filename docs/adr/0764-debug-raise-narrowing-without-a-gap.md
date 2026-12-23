# 0764 — Narrowing a module's raise patterns never leaves a kept function untraced (kept ones first, then the rest one by one)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-14, under spec §13.0 · **Tickets:** DBG-14 · **Related:** ADRs 0603 (raise notices), 0651 (armed on load), 0761 · **Amends:** ADR 0651 (how a module is narrowed)

## Context
DBG-14's new gated test, `beam_elixir::call_trace_beside_held_callers`, ends by checking
that the raise session still works after two C-20 call traces have stopped. It loads
`Shop.BeamLab.Other` (`beam load_other`) and makes it raise (`beam other 7`). In the first
run of the acceptance loop (load 35, the suite 7 times slower than when idle) the notice
never came: "a raise notice after the traces stopped: timed out; paused 0". The test had
passed 4 times at load 9–12. Nothing in the test or in C-20 touches the raise session,
so the cause had to be in the session itself.

## Research
- **The narrowing (ADR 0651).** A module loaded while raise notices are on is traced in
  full by the loader (`trace:function(S, on_load, …)`). It is then narrowed to the
  functions that raise themselves, either at its first event or at the recorder's 1 s
  tick, whichever comes first. The narrowing was two steps: untrace the whole module
  (`{M, '_', '_'}`, false), then trace the kept functions again.
- **The gap.** Between those two calls the kept functions are untraced. A
  `trace:function` call returns only after every scheduler has passed a safe point:
  144 µs per call on an idle VM (OTP 29.2, 1,000 calls), and much longer when the
  schedulers wait for the CPU. The recorder also runs at low priority, so under load it
  can be descheduled between the two calls.
- **When it hits.** `beam load_other` loads `Other`, and `beam other 7` calls
  `Other.boom/1` a command round trip later. Under load that interval is hundreds of
  milliseconds. When the tick falls inside it, the tick narrows `Other`, and a `boom/1`
  call made inside the gap has no exception trace, so no notice is sent. The first-event
  path cannot cause it here, because `boom/1`'s own event is the first one. But a module
  whose first event comes from another function has the same gap.
- **Measured** (scratch module, OTP 29.2). One process called a raising function 100,000
  times while another narrowed the module in a loop:

  | Narrowing | Raises seen | Missed | Narrowings during the calls |
  |---|---|---|---|
  | Untrace all, then trace the kept one (before) | 15,587 and 7,048 | 84,413 and 92,952 | 2 and 1 |
  | Trace the kept one, then untrace the others one by one (after) | 100,000 and 100,000 | 0 and 0 | 1 and 1 |

  So one or two narrowings hid most of the calls made meanwhile: each `trace:function`
  call waits for the busy scheduler.
- I could not prove that the tick fell inside the gap in the failed run, because the
  helper keeps no log of it. It is the only path in the session that unarms a raising
  function, and the gap is certain by construction.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Trace the kept functions first, then untrace each other function that is still traced (`trace:info/3`), one call each; nothing kept: the module in one call** | A module loaded at runtime with raising functions costs one call per function, once per load (about 144 µs each idle, so about 7 ms for 50 functions, in the low-priority recorder); a module that is not traced costs one `trace:info` per function (0.15 µs) and no untrace calls, which is cheaper than before (288 µs for the module-wide untrace) | No missed raise after a load or a reload | — | The recorder is busy for that time; notices queue behind it |
| B. Keep the two-step narrowing and also trace the module's raising functions on the tick backstop | No cost | Still a gap; it only shortens the time until the next arming | — | Hides the fault |
| C. Do not narrow modules that have raising functions (keep the loader's full pattern) | Every return of every function in the module sends a message until `MAX_RETURNS` untraces it | No gap | — | The cost ADR 0603 avoided |
| D. One match spec on `{M, '_', '_'}` that keeps the kept functions and drops the rest | One call | No gap | — | A match spec cannot select by function name: the head matches arguments only |

## Decision
**A.** `raise_narrow/5` calls `narrow_patterns/3`:
- Nothing to keep: untrace `{M, '_', '_'}` in one call.
- Otherwise, set `?RAISE_MS` on each kept function first (already traced if the loader traced it, so setting it again changes nothing). Then go through `erlang:get_module_info(M, functions)`, minus the kept functions, and untrace each one that `trace:info(S, MFA, traced)` reports as traced (`local` or `global`).

## Consequences
- A raising function stays traced from its module's load to its last notice.
- Narrowing costs one `trace:function` call per function of a module loaded at runtime
  that has raising functions, once per load. Modules from before raise notices were
  turned on cost no untrace call at all.
- In the acceptance loop after this change (20 full gated suites, load 3–58),
  `call_trace_beside_held_callers` and `beam_only_on_phoenix` passed 20 of 20, with no
  missed notice (docs/progress.md, DBG-14).

## How to overrule
Restore the two lines in `raise_narrow/5`: untrace `{M, '_', '_'}`, then trace the kept
functions. Option C is the alternative without a gap, at the cost ADR 0603 avoided.
