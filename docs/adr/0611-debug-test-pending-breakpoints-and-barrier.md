# 0611 — Debug test: breakpoints wait by name, and the formatter's `init` holds the run until they are armed

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-08, under spec §13.0 · **Tickets:** DBG-08 · **Related:** ADRs 0092, 0493, 0525, 0551, 0610

## Context
The IDE binds the debug session while the VM boots. At that point:
- the project's modules are not on the code path yet (Mix adds `_build/test` later);
- the test modules do not exist yet (they compile when the run starts).

A plain BREAKPOINT_SET gets NOT_FOUND for both. The engine cannot keep such a breakpoint
under an atom either: strings from the host never become atoms (ADR 0525).

Once Mix runs, the ExUnit runner starts while the files are still compiling
(`ExUnit.async_run/0`, ADR 0610). The first test could run before any breakpoint is armed.
The ticket requires the formatter to install pending breakpoints in its `init`, before the
first test runs.

## Research
- **The formatter's `init/1`** runs synchronously in the runner: `EM.add_handler` inside
  `ExUnit.Runner.configure`, before `suite_started` and `async_loop`. While `init` waits,
  no test starts. Compiling goes on in parallel.
- **A test module becomes runnable** at `@after_compile` (`ExUnit.Server.add_module`).
  The tracer's `on_module` comes just after that, in the same compiling process. So a
  breakpoint armed in `on_module` is armed before the module's tests can run only if the
  runner is still held; it is held while `init` waits.
- **The IDE's requests are ordered per connection** (ADR 0493). A request sent after every
  breakpoint therefore marks that all of them have been handled.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. SET_PENDING by name; the engine keeps unknown modules' breakpoints in `iridis_dbg_capture` and arms them when the module is defined or found. TEST_READY after the sets. The formatter's `init` waits for TEST_READY and for every named test file to compile, then arms what is findable and re-checks** | A few ETS operations per module; the wait is the compile, which happens anyway | Breakpoints set before the run stop, in tests and in the code they call | The tree and the gutter show them unverified until armed, as for the app | A run whose IDE never attaches waits 60 s, then runs and says so |
| B. Retry BREAKPOINT_SET on a timer until modules appear | Polling | A test can run before the retry | Flicker | Races |
| C. Atoms from host strings | — | — | — | Atom table growth (ADR 0525) |
| D. `mix test --no-start` plus a manual start | — | Changes the user's app start | — | Breaks projects that rely on the app |

## Decision
- **A.**
- **Protocol** (in this ticket's range):
  - methods 0x0340 BREAKPOINT_SET_PENDING, 0x0341 BREAKPOINT_CLEAR_PENDING and
    0x0342 TEST_READY;
  - no new events: arming reports BREAKPOINT_RESOLVED (0x0404);
  - feature `test_modules`.
- **SET_PENDING** takes BREAKPOINT_SET's parameters, including DBG-05's condition, log and
  hit count.
  - If the module is loaded or its `.beam` is on the path, it is set at once.
  - Otherwise it is stored by name and line, with scope and options, and answered with an
    unverified view (`reason: not_loaded`).
- **`iridis_dbg_capture`** holds the pending table.
  - `put/2`, from the tracer, inserts the module and then arms its pending entries in the
    compiling process.
  - `add_pending/3` inserts the entry and then looks for the module.
  - One of the two always sees the other. Only the one that takes the entry arms it.
- **The barrier.** `Iridis.ExUnitFormatter.init/1` calls `Iridis.ExUnit.Debug.await/0`
  (`iridis_dbg_capture:await/2`). It waits until both:
  - TEST_READY has been received;
  - each file named in `IRIDIS_EXUNIT_DEBUG` has passed the tracer's `:stop`.

  Then it arms every pending entry whose module can now be found (project code) and asks
  the engine to re-check all breakpoints (`modules_changed all`). Only then does the first
  test run.
- **Timeout.** After 60 s the run goes on. It prints why on stderr: either the debugger did
  not attach or a named file did not compile.
- **Host.**
  - `DebugSession::bind_test_run` puts the model in test-run mode: every SET goes out as
    SET_PENDING, every CLEAR as CLEAR_PENDING, and TEST_READY follows the attach's sets.
  - `ide_exunit::DebugRun` carries the helper and the channel variables.
    `RunOptions.debug` composes `ERL_AFLAGS` (`+D`, the helper, the formatter, both restore
    variables holding the user's own value) and sets `IRIDIS_EXUNIT_DEBUG` from the
    request's file arguments (`:line` suffixes removed).
- **Targets.** Debug is offered for files, modules, describes, tests and the failed set,
  whose commands name their files. It is not offered for the suite or an umbrella app:
  their files are directories, which the barrier cannot wait for.

## Consequences
- The gated phoenix test measured start to first stop at p50 501–610 ms. The plain run of
  the same test took 517–578 ms. Figures in ADR 0612.
- A breakpoint set while the test runs (after the barrier) uses the same path. Its module
  is on the path by then, so it is set at once.

## How to overrule
Pick B or D. The barrier lives in `Iridis.ExUnit.Debug.await/0` and
`iridis_dbg_capture:await/2`; the host's mode is `Model::bind(…, test_run)`.
