# 0255 — Stale test runs on save: debounce, coalescing, deferral to user runs

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase D core, under spec §13.0 · **Tickets:** D-04

## Context
T6 (ADR 0004) promoted `mix test --stale` on save to alpha, opt-in (TE-05). It must never
overlap or delay the user's own test runs (MX-05 queue, ADR 0170), never run in untrusted
projects (§9.2), and its result is what `s2f.test` measures for stale runs.

## Research
- `mix test --stale` (Mix, Apache-2.0, behaviour only): runs the test files whose modules,
  or modules they depend on at compile/runtime, changed since the last `--stale` run; the
  manifest lives in the test build root, so runs share that root's lock with every other test
  run. A run that is interrupted does not record its manifest, so the next `--stale` selects
  the same files again (checked: a stale run cancelled for a user run, then re-armed, ran
  all 80 tests of its generated project, `tests/phase_d.rs`). After editing one module of
  the library fixture, `--stale` ran only the test module referencing it.
- Editors save in bursts: "save all", format-on-save rewriting the buffer, auto-save on focus
  loss. Such a burst is expected to span tens of milliseconds (not measured here); a debounce of 150 ms coalesces it while adding
  little to `s2f.test` (the run itself takes ≥ 0.5 s of toolchain time).
- The queue serialises jobs per build root; a stale run queued first would make a user run
  wait for it, which T6 forbids.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Pure scheduler with injected clock: 150 ms debounce from the last relevant save; one run at a time, saves during it give one follow-up; deferred while a user test is queued/running; a user run request cancels the active stale run and re-arms it** | 150 ms added at most; no duplicate runs; the user's run never waits | Policy unit-tested without processes; `StaleRunner` wires it to `TestJob` | Status: waiting/deferred/running is explicit | Re-armed run repeats tests the user's run may have covered |
| B. Run on every save | No debounce cost | — | Bursts start and cancel runs | Wastes the build root, interleaves output |
| C. Queue the stale run like any job (FIFO) | — | Simpler | User runs wait behind stale runs | Violates T6 |
| D. Longer debounce (1 s) | +850 ms to `s2f.test` | — | Fewer runs on slow typists who save often | — |

## Decision
Option A (`ide_exunit::stale`).
- `StaleSettings { enabled: false, debounce: 150 ms }` by default.
- Relevant saves: `.ex`/`.exs` under the root, not under `deps/`, `_build/` or a hidden
  directory.
- `StaleScheduler::poll(now, trusted, user_busy)` → `Idle | Waiting{until} | Deferred |
  Start(mix test --stale in the root)`; `user_run_requested()` says whether to cancel the
  active stale run; `finished(outcome, now)` re-arms only after a cancel for a user run.
- Untrusted: pending saves are dropped, not replayed when trust is granted later.
- The run's origin is `Origin::User` (the queue's definition includes save-triggered runs the
  user enabled) and its catalog reason `RunReason::Stale`.

## Reasoning
1. **Performance.** The debounce is the only latency the scheduler adds and it is short; one
   run at a time and coalesced follow-ups keep the build root free for the user.
2. **Developer experience.** The user's own test run always wins: it cancels a stale run
   instead of queueing behind it, and the stale set comes back afterwards. Off by default, so
   nobody gets surprise runs.
3. **UI polish.** Explicit states let the status item say "stale tests: waiting / deferred
   for your run / running" instead of a generic spinner.

## Consequences
- The GUI calls `user_run_requested()` before starting a user `TestJob` and passes
  `user_busy` to `tick`.
- Toolchain time of the stale run is not gated; the IDE overhead is (ADR 0256).

## How to overrule
Change `DEFAULT_DEBOUNCE`, or make `poll` ignore `user_busy` (FIFO) — the tests in
`stale.rs` pin the current policy.
