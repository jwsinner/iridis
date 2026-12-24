# 1370 — The debug agent makes a module's first load in a process of its own, and lets held tests in the middle of a load go

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AJ, under spec §13.0 · **Tickets:** hardening AJ (review of batch AG, finding 1) · **Amends:** ADRs 1313, 1340 · **Related:** ADRs 0520, 0562

## Context
While a process is paused in a debug test run, the agent suspends the run's test processes
(ADR 1313). ADR 1340 named a risk it had not reproduced: a test suspended in the middle of
loading a module could keep the code server waiting on it. The review of batch AG
reproduced it, and it is worse than a wait: the whole debug session deadlocks.

- On OTP 26 and later the code server lets one process load a module at a time. A client
  of `code:ensure_loaded/1` asks for the object code
  (`get_object_code_for_loading`); the code server answers and keeps the module's
  loading slot for that client until it sends `load_ok` (or exits). Every other load of
  the same module waits in a queue.
- The agent suspends a test that has its answer but has not yet sent `load_ok`. The slot
  stays the test's while it is suspended.
- The user sets a breakpoint in that module, or steps into a call to it. The agent
  instruments it, and instrumenting starts with `code:ensure_loaded/1`
  (`iridis_dbg_compile:module_file/1`; also `iridis_dbg_step:allowed/3`). The agent waits
  in the queue behind the test, and the test is resumed only by the agent. Nothing ends
  it: the breakpoint, CONTINUE and detach time out; only killing the VM gets out.

## Research
- `code_server.erl` (OTP 29.2, kernel 11.0.5): `schedule_or_run_loader/4` queues
  `get_object_code` and `load_module` actions per module; `handle_loader(get_object_code,
  …)` monitors the client and returns `keep`, so the slot is released by `load_ok`,
  `load_error` or the client's `DOWN`. A client that is suspended sends none of them.
- What else in the agent can wait on a held test (audited):
  - `code:load_binary/3` (instrument, restore) takes the same slot, but only for a module
    that is loaded already (instrumenting loads it first); a client takes the slot across
    its own run only for a module that is *not* loaded. A reload from the compiler tracer
    (`instrument_bin/4`) loads a module Mix just compiled; its old `.beam` was deleted, so
    a test's load of it fails at once and keeps no slot.
  - `code:which/1`, `code:root_dir/0`, `code:lib_dir/1`, `code:where_is_file/1`,
    `code:get_object_code/1`, `code:is_loaded/1` (ETS) and `code:soft_purge/1` are
    answered by the code server itself, which never waits on a client. A soft purge's
    `check_process_code` requests run as system tasks, which a suspended process still
    runs: measured, `erlang:check_process_code/2` on a suspended process answered in 0 ms
    and `code:soft_purge/1` returned `false` at once.
  - `process_info/2` on a suspended process answers (status, queue length, stack).
  - The agent's logging (`logger:log/4`) writes through handlers whose processes are not
    test processes; values are rendered and expressions evaluated in processes of their
    own with deadlines (ADRs 0570, 0571); the guard and the restorer are waited for with
    monitors and deadlines (ADRs 1343, 1344).
  - Left as residual risks: a compiler pass or an Elixir module that the agent's own
    compile (or a failed condition's message, `Exception`) loads on demand, at the moment a
    held test is loading the same module for the first time. In a test VM Mix has already
    compiled the test files, so the compiler and Elixir's parser are loaded.
- Other tools: the JVM debugger interface documents the same trap for method invocation:
  with `INVOKE_SINGLE_THREADED` only the invoking thread runs, and a deadlock can occur
  if a suspended thread holds a lock (a class being initialised included) that the
  invocation needs. Its answer is to resume the other threads for the invocation, as A
  does for the held tests that are loading.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The first load runs in a loader process; while the agent waits, held tests in the middle of a code load are resumed (held again after the message); after 1 s the agent stops waiting (chosen)** | One `erlang:module_loaded/1` for a loaded module (the usual case); a spawn for a first load | The breakpoint arms in milliseconds; a load that cannot finish (a paused `@on_load`) answers `not_loaded` after 1 s and the tick tries again | The usual "not loaded yet" text if it gives up | None known |
| B. Release every held test around any instrument | Same | Every test runs for the length of the compile (tens of ms) while a process is paused; a 100 ms `assert_receive` can run out | — | Undoes ADR 1313 for that time |
| C. Never suspend a test that is in the middle of a load | A stack read per test per hold | — | — | A race: the test enters a load just after it was checked |
| D. Run the whole instrument in an auxiliary process with a deadline | A copy of the instrumented-module record (tables, analysis) for every instrument | Same as A | — | Killing it in the middle of a load leaves a copy the agent does not know |

## Decision
**A.**
- `first_load/2`: a module that is not loaded is loaded by a monitored loader process
  (`code:ensure_loaded/1`). Every ?LOAD_POLL_MS (10 ms) the agent resumes the held tests
  whose stack is in `code`, `code_server` or `error_handler` and marks the hold for a
  re-sync, so they are held again after the message once their load is done.
- After ?LOAD_WAIT_MS (1 s) the agent stops waiting: the module is `not_loaded` (the
  breakpoint waits, the step does not enter it) and the loader goes on by itself. The next
  try (the tick) waits ?LOAD_RETRY_MS (100 ms) for that same loader instead of starting
  another.
- Used before `iridis_dbg_compile:instrument/2` (breakpoints, the tick's retries, steps,
  the line table) and before a step's `iridis_dbg_step:allowed/3`.

## Tests
Gated, `ide-runtime/tests/debug_rules_elixir.rs` (OTP 29.2, `+D`):
- `a_test_held_while_it_loads_a_module_does_not_block_the_agent`: a call is paused; a fake
  test process (in ExUnit's table, as the rules lab fakes it) starts the first load of
  `Rules.Lazy` while the code server is held back, which goes on once the agent has
  suspended the test, so the slot is the held test's. A breakpoint in `Rules.Lazy` is now
  verified in 14 ms, the test is held again, and once the call continues it runs.
  **Main:** the breakpoint and the continue timed out (5 s each), the agent's stack was
  `code_server:call/1 ← code:ensure_loaded/1 ← iridis_dbg_compile:module_file/1 ←
  iridis_dbg_compile:module_code/1 ← iridis_dbg_compile:instrument/2 ←
  iridis_dbg:instrument/2 ← iridis_dbg:set_bp/5`, and the test stayed suspended.
- `a_load_that_cannot_finish_does_not_block_the_agent`: a process that is not a test is
  suspended by the lab in the same place, so the load cannot finish. The breakpoint is
  answered `unverified`, `not_loaded`, in 1.0 s, the agent goes on answering, and once the
  process is resumed the tick arms the breakpoint and it stops. **Main:** the breakpoint
  request timed out (5 s).
- Both 20 times in a row: 20 of 20 each.
- The lab calls `Rules.Lazy` by a name made at run time: Elixir 1.20's compiler loads the
  modules a script calls directly (for their types) when it compiles the script, so in a
  test run most modules a test file calls are loaded before the first test, and first
  loads during a test are of modules it reaches indirectly.

## Consequences
- A breakpoint in a module that cannot load within 1 s (its `@on_load` is paused at a
  breakpoint, or a process someone else suspended holds its load) is reported
  `not_loaded` instead of hanging the session, with a `notice` log line ("… is still
  loading after 1000 ms …"); the tick arms it once it is loaded.
- `docs/debug-protocol.md` describes the first load.

## How to overrule
Make `first_load/2` return `{ok, St}` at once: the agent loads in its own process again.
