# 1312 — A debug agent tick that raised is armed again

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AD, under spec §13.0 · **Tickets:** hardening AD (review of the debugger and the test runner, finding 3) · **Related:** ADRs 0520, 0523, 0561, 0914

## Context
The agent handles every message under `try` (ADR 0520): a bug costs that message, not the
session. Its 1 s tick handler ran `arm_tick(tick(all, St#st{tick = undefined}))`. When
`tick/2` raised, `handle/2` went on with the state from *before* the message. That state's
`tick` still held the reference of the timer that had just fired, and `arm_tick/1` arms
only when `tick` is `undefined`. So no timer ran again for the rest of the session. These
were all lost:
- pending restore and load retries;
- restoring step-instrumented modules after their 30 s linger;
- re-instrumenting a breakpoint module after a reload that the compiler tracer missed;
- re-installing the compiler tracer.

The reviewer found the mechanism but no way to make `tick/2` raise. Any bug in the code it
calls (instrumenting, line tables, the BEAM-only re-arming) would have done it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `handle/2`'s catch arms the tick again when the failed message was the current tick; a test-only fault hook shows it (chosen)** | None in the normal path; a tick that keeps raising costs its work once a second | Every tick duty survives a bug in one tick | — | A tick that always raises retries every second (bounded; as before a bug costs that message) |
| B. Clear `tick` before the work, inside the handler | Same | Same for `tick/2`, but not for a raise in `reload_check/0` or `sync_raises/2` after it | — | — |
| C. `try … after arm_tick` around `tick/2` | Same | Same as B | — | A second `try` beside `handle/2`'s |
| D. Leave it | — | The tick can stop silently | — | — |

## Decision
**A.**
- `handle/2`'s catch calls `rearm_after_crash/2`. For `{timeout, Ref, tick}` with `Ref`
  the state's `tick`, it clears `tick` and calls `arm_tick/1`. The partial work of that
  tick is lost, and the next tick does it again.
- The same catch also answers a compile waiting on `{iridis_dbg_reloaded, …}` (ADR 0914),
  so a raise while instrumenting reloaded code no longer leaves Mix's compile waiting its
  5 s.
- **Test-only fault hook.** `fault(tick)` at the start of the tick reads the persistent
  term `{iridis_dbg, fault}`, a list of points, and raises when it names `tick`. It is
  never set outside tests. It costs one `persistent_term:get/2` a second, a constant-time
  read that copies nothing.

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::a_tick_that_raised_keeps_ticking`
  (OTP 29.2, `+D`). A breakpoint is set in `Rules.Plain`, and the tick raises for 2.5 s
  (the hook). Then the module is recompiled on disk and loaded with `code:load_file/1`,
  which is the tick's to notice. A call stops at the breakpoint in the new code and
  returns 200.
  - **Main with the hook but without the fix:** no stop. The tick had stopped and the
    reloaded module ran without its breakpoint ("the reloaded module stops: the tick
    re-instrumented it").

## Consequences
- None for users when nothing raises.

## How to overrule
Remove `rearm_after_crash/2`; the hook can stay.
