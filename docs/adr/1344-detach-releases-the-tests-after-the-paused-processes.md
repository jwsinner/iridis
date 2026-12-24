# 1344 — Detach releases the held test processes after the paused processes are resumed

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AG, under spec §13.0 · **Tickets:** hardening AG (review of batch AD, finding 5) · **Amends:** ADR 1313

## Context
Detach resumed the held test processes first, then stopped the BEAM-only parts, the
compiler tracer, turned every line off, killed readers, deciders and evaluators, and only
then asked the guard to resume the paused processes. In that gap a test waiting on a
paused process ran with whatever was left of its wait, and could time out just before the
reply came. With the IDE's Stop on a debug test run (detach, then cancel) it rarely
matters; with a detach that lets the run go on (the user ends the debug session) it fails
a test that would pass.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Release the tests right after the guard has stopped (chosen)** | None | The tests run again with the paused processes already running | — | If the guard does not answer within 2 s, the tests are released anyway |
| B. Release them in the guard | — | Same | — | The guard knows nothing of tests |

## Decision
**A.** `detach/1` calls `release_tests/1` after `{iridis_dbg_guard_stopped, Guard}` (or the
guard's `DOWN`, or 2 s), before restoring the disk code.

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::detach_releases_the_tests_after_the_paused_processes`
  (OTP 29.2, `+D`): a fake test process held while a call is paused gets a message that
  makes it note, as soon as it runs, whether the node's debugger slot is still taken.
  Detach. Now it notes `free`, and the call's result arrives. **Main:** `taken`, so it ran
  before the guard had resumed the paused call.

## Consequences
None beyond the order.

## How to overrule
Move `release_tests/1` back to the start of `detach/1`.
