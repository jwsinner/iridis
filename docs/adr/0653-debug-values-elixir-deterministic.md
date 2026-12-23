# 0653 — `values_elixir` made deterministic: no anonymous function on a breakpoint line, a log point never pauses, compiling gets its own bound

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for DBG-13, under spec §13.0 · **Tickets:** DBG-13 · **Related:** ADRs 0570, 0574, 0578

## Context
The gated `values_elixir` test failed once at load 17 with "still paused" and passed on
rerun. The ticket asks for 20 passes in a row in the full gated suite.

## Research
Looping the test under the other agents' load (25–58) gave three failure causes:
1. **A second stop after resume.** The large-value check breaks on
   `variables.ex:115`, `map = Map.new(list, &{&1, &1 * &1})`. `erl_debugger` line
   breakpoints apply to every function on the line, including the anonymous function
   compiled from the capture. After Continue, `Map.new/2` calls the closure, and the
   process stops again on line 115, in `-large/1-fun-0-`. A probe saw it: "stopped again
   in -large/1-fun-0- at Some(115)". Whether `gone()` sees the process resume before
   the second stop depends on timing.
2. **A log point that paused.** A decider that times out or crashes is a condition
   error (ADR 0574), so the process pauses with it. That holds for a log-only
   breakpoint too, so under load a log point's first hit could pause the process. The
   test then waited for a result that never came ("no result timed:").
3. **Compiling counted against the 1 s bound.** On a first hit the decider reads the
   module's environment and compiles the expression before it runs it. Under load that
   alone can take over 1 s.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Fix each cause: the fixture's line 115 calls a named function (`&square/1`); a failed decision of a breakpoint without a condition is a log error (reported, the process continues); the 1 s bound starts after compiling, which gets 10 s** | One extra message per first hit | A log point never stops the app; a slow first compile is not "your expression is slow" | Error texts say which bound was hit | — |
| B. Longer timeouts and retries in the test | — | Hides the engine's log-point behaviour | — | Still flaky under enough load |
| C. Breakpoints skip anonymous functions on the line | — | A breakpoint inside a one-line `fn` would stop working | — | Changes user-visible semantics |

## Decision
- **A.**
- **Fixture:** `variables.ex` line 115 is `map = Map.new(list, &square/1)`, with
  `defp square(x), do: {x, x * x}` at the end of the file, so no line number above it
  moves. The test also checks the value after resume (`large: {500, 500}`).
- **Engine:** `decision_kind/2` makes a failed decision a `condition` error when the
  breakpoint has a condition (the process stops with it, ADR 0574), else a `log` error:
  it is reported and the process continues.
- **Engine:** `decide/3` first prepares the condition and the log message (reads the
  frame, compiles; `prepare_part/4`), then runs them (`run_prepared/1`). When it
  compiled something it sends `{iridis_dbg_deciding, D}`. The agent's timer is
  `DECIDE_PREP_MS` (10 s) until then, and `DECIDE_MS` (1 s) from then on. With nothing
  to compile it is `DECIDE_MS` from the start and no extra message is sent. The timeout
  text says which bound was missed.
- **Test:** a slow log message (`"slow #{Process.sleep(1500)}"`) must report "did not
  finish" twice while the process keeps running.

## Consequences
- Measured, gated suite at load ~54: a false condition 86.1 µs per hit, a hit count
  4.0 µs, a log point 80.2 µs; the slow log message's 2 hits ran on in 2.0 s.
- A log point whose message cannot be worked out no longer stops the app. Its error is
  reported like any breakpoint error and shows in the status bar.

## How to overrule
Pick B: revert `decision_kind/2` to `condition` everywhere and the decider to one timer.
