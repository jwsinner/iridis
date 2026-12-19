# 0612 — Debug test: `--trace` turns the timeouts off; results come through the usual formatter; Stop detaches, then cancels

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-08, under spec §13.0 · **Tickets:** DBG-08 · **Related:** ADRs 0091, 0094, 0551, 0610, 0611

## Context
A test paused at a breakpoint must not be killed by ExUnit's per-test timeout (60 s by
default). Its result must still reach the Tests view. Cancelling while it is paused must
end the run cleanly, with no VM left behind.

## Research
- **Timeouts.** ExUnit's runner (`ExUnit.Runner.get_timeout/2`, Elixir 1.20.5) returns
  `:infinity` when `trace: true`, whatever `@moduletag timeout:` says. `mix test --trace`
  sets `trace: true`, and with it `max_cases: 1`: tests run one at a time and print as
  they run.
  - `--timeout 0` is rejected: it must be a positive integer.
  - `ExUnit.configure(timeout: :infinity)` would need code in `test_helper.exs`, and
    `@tag timeout:` overrides it.
  - `assert_receive`'s own timeout (`assert_receive_timeout`, 100 ms by default) is not a
    test timeout. It is unchanged: a test paused between a send and its
    `assert_receive` can still fail that assertion.
- **Results.** The run is the same `mix test` with the same `Iridis.ExUnitFormatter`, so
  every event reaches the `TestJob` and the catalog as for Run. The gated test sees
  `TestFinished(Passed)` for the debugged test in the runner's stream.
- **Cancel.** The runner cancels with SIGTERM (the VM's `init:stop`) and kills after 2 s.
  Measured on phoenix, with the test paused at a breakpoint:
  - detach first, then cancel: `Finished(Cancelled)` after 44–55 ms;
  - cancel without detaching (the run dock's own Stop): 44 ms.

  In both cases the VM's OS process was gone afterwards (`/proc/<os_pid>`). A paused
  process is only waiting in a `receive`, so `init:stop` takes it down with everything
  else.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `--trace` added to a debug run's command** | Serial tests (`max_cases: 1`), which is what a debug session wants anyway | Timeouts off whatever the tags say; output shows which test is running | The command shown in the dock says `--trace` | — |
| B. `ExUnit.configure(timeout: :infinity)` from the formatter's boot | Keeps async | `@tag timeout:` still kills a paused test | — | Reaches into ExUnit's config |
| C. Leave the timeouts | — | A paused test dies after 60 s | — | — |

Cancel: **detach then cancel** (the IDE's Stop) versus **cancel only**. Both end the VM.
Detaching first resumes the paused processes and restores the original modules before
`init:stop`, so applications shut down as in a plain run instead of around paused
processes.

## Decision
- **A**, plus "detach then cancel" for the Debug view's Stop and the Tests view's Stop of
  a debug run.
  - The workspace detaches, waits up to 1 s for the engine to confirm, then cancels the
    job.
  - The run dock's per-run stop cancels directly; that ends cleanly too.
- **Measured** on phoenix, one controller test, 3 rounds, release build, load 6–10 on 16
  threads:

| | p50 | max |
|---|---|---|
| plain run (`mix test file:4`) | 517–578 ms | 618 ms |
| debug run, two stops resumed at once | 545–659 ms | 825 ms |
| start → first stop (test body) | 501–610 ms | 780 ms |

  The debug run's extra cost (`+D`, the helper, the capture, the barrier, instrumenting
  two modules) is about 30–80 ms.
- **No new budget is proposed.** ADR 0494's `debug.break` budget covers a hit. Start to
  first stop is dominated by Mix's boot and is not a frame-path latency.

## Consequences
- Debug runs are serial. A suite-wide debug run is not offered (ADR 0611).
- Open: `assert_receive` timeouts still apply while paused. A later ticket could raise
  `assert_receive_timeout` in debug runs.

## How to overrule
Pick B: drop `debug::with_trace` in `ide_exunit::runner` and configure ExUnit from
`Iridis.ExUnit.Debug.boot/0`.
