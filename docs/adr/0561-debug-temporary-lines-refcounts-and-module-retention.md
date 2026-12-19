# 0561 — Temporary lines are reference-counted; modules stay instrumented while in use, then linger

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-04, under spec §13.0 · **Tickets:** DBG-04 · **Related:** ADRs 0523, 0560, 0562

## Context
Steps and user breakpoints enable the same `erl_debugger` lines. Several processes can
step through the same function at once. A user often clears the breakpoint that stopped a
process and then steps. DBG-02 restored the disk code as soon as the last breakpoint of a
module went. The paused process then returned into old code, so no later step line could
stop it.

On the BEAM, instrumenting a module after a process entered it does not change that
process's existing frames: they return into the code they were called in. Steps therefore
instrument callees on the way in (ADR 0562). Callers are never instrumented on the fly,
because it would not help.

## Decision
- **Reference counts.** Each `{Module, Line}` has a count of the steps and follows that
  hold it (`temp`). A line is enabled while some user breakpoint resolves to it **or** its
  count is positive (`sync_line/3`). A step's lines are added when it starts and removed
  when it ends, whether it stopped, was cancelled or its process exited.
- **A module stays instrumented while it is in use.** In use means any of:
  - a breakpoint is in it;
  - a temporary line is in it;
  - a paused process has a frame in it (`mods` of each paused entry: the stop's frames).
- **Linger.** A module kept for those reasons, or instrumented by a step, is restored once
  nothing has used it for `linger_ms`. The default is 30 s. The 1 s tick checks it
  (`linger/1`). STEP_OPTIONS can set `linger_ms` (0–600,000) for tests and tuning. A
  module that lingers is still the same instrumented code, so a step that comes back costs
  no recompile.
- **Clear says why.** BREAKPOINT_CLEAR on a module that stays answers `restored => false,
  kept => in_use | linger`.
- Detach still restores everything at once (ADR 0520).

## Consequences
- A paused process can always step after its breakpoint is cleared.
- The DBG-02 gated test (`crates/ide-runtime/tests/debug_elixir.rs`) checks the new rule:
  clearing while a process is paused there gives `kept => in_use`, and the disk code is
  back once the process left.
  - The "load pending on old code" case is now reached deterministically. A request blocks
    in `Shop.Catalog`'s disk code (the catalog Agent is suspended by the lab script) while
    Catalog is instrumented and restored. The restore is `pending` until the request
    finishes. No process is killed.
- Modules may stay instrumented for up to 30 s after the last step. The cost is the
  instrumented code's line checks, which are free while their lines are off.

## How to overrule
Lower the default linger, or restore at once after the last use. Keep the in-use rule:
without it, stepping after clearing a breakpoint breaks.
