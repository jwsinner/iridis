# 1310 — A module left instrumented at detach is taken over by the next session and restored when it is free

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AD, under spec §13.0 · **Tickets:** hardening AD (review of the debugger and the test runner, finding 1) · **Amends:** ADRs 0520, 0523 · **Related:** ADRs 0561, 0914

## Context
The engine instruments a module by loading a debug copy over its disk code. The disk code
then becomes the module's *old* code. Any process still running it (a `receive` loop
spawned from the module, a process sleeping in it) keeps it in use. Getting the disk code
back means loading it again, and the VM only allows that once the old code is purged.
The engine never purges code in use (ADR 0523), because that kills those processes.

At detach, such a module's restore was `pending`. A restorer retried it every 250 ms and
gave up after 30 s (`?RESTORE_RETRY_MS`, ADR 0520). After that the debug copy stayed
loaded for the VM's life. The next session's `read/2` then saw that the loaded code's MD5
differed from the `.beam` on disk and refused the module as `stale_beam`. Every breakpoint
in it stayed unverified until the app restarted. The reviewer confirmed this on OTP 29.2
with `+D`, and the scenario is common with DBG-09 (debugging the running app): break in a
module that has a spawned loop, clear, detach, attach again a minute later.

## Research
- **The VM.** `code:soft_purge/1` refuses while any process runs the old code.
  `erlang:check_process_code(Pid, M)` answers for one process from its own stack, so it
  costs that process's stack and nothing else. `soft_purge` asks every process.
- **A process in a local `receive` loop never leaves the old code** until it makes a
  fully qualified call into the module or exits. Retrying the restore for longer does not
  help while the loop runs. What fails is the *next session*, not the restore.
- **The module MD5** (`erlang:get_module_info(M, md5)`, `beam_lib:md5/1`) covers code,
  atoms, imports, exports, funs and literals, not attributes. An attribute in the debug
  copy changes nothing the engine compares, and `module_info(attributes)` reads it from
  the loaded code.
- **Recompiling is deterministic.** The same disk debug info, compiler, helper and options
  give the same binary. Measured: a second agent's recompile of the loaded copy's module
  had the same MD5, so adopting it needs no load (gated test below).
- **Other debuggers.** OTP's `int` re-interprets and never restores, so modules stay
  interpreted until `int:n/1`. `edb` keeps no state across sessions. IntelliJ's and VS
  Code's JVM debuggers drop their class redefinitions with the JVM. No prior art for
  "adopt our own earlier copy".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Mark every debug copy with its disk MD5; the next agent adopts a marked copy, takes over the restorer's modules, and the restorer retries without a deadline, checking only the processes in the way (chosen)** | Restorer: ≤ 16 `check_process_code` a second per module, a full `soft_purge` only when they are clear (or every 30 s); adopting loads nothing | Breakpoints in the module work in the next session; the disk code comes back as soon as the loop ends | The Detach state names the modules left, and the log says why | A copy made by an older helper is not the same binary: it is loaded over, which waits like any pending load |
| B. Restorer without a deadline only | Same restorer | The next session still gets `stale_beam` while the loop runs, which is the reported failure | — | — |
| C. Mark and adopt only | — | A session that never comes back leaves the copy for the VM's life | — | — |
| D. `code:purge/1` after a while | — | Kills the user's loop | — | Forbidden (ADRs 0492, 0523) |
| E. Keep 30 s, tell the user to restart | — | The reported failure | — | — |

## Decision
**A.**
- **Mark.** `iridis_dbg_compile` adds `-iridis_dbg_disk_md5(DiskMd5)` after `-module` in
  every debug copy, where DiskMd5 is the module MD5 of the disk code the copy came from.
  `read/2` accepts a module whose loaded code is not the disk code if its mark names the
  disk code's MD5. Then `load_unless_loaded/4` compares the new copy's MD5 with the loaded
  code's. If they are equal, the copy is adopted without a load, and lines the earlier
  session left on are turned off. If they differ, the copy is loaded over as usual: it is
  pending while the loop runs, never purged. A marked copy of *other* disk code (the
  `.beam` was recompiled since) is still `stale_beam`.
- **Restorer.** At detach the modules left pending go to `iridis_dbg_restorer`, a
  registered process of its own. It keeps going until they are restored, with no
  deadline. Once a second it checks only the processes that blocked the last try
  (`runs_old_code/2`, at most 16). It tries the restore, whose `soft_purge` checks every
  process, when they are clear, and at least every 30 s (every 5 s when no blocking
  process is known, as when only a fun holds the old code). It logs at `notice` (domain
  `[iridis, debugger]`, so the Logs view shows it) which modules wait and for which
  processes, and logs again when each is back.
- **Takeover.** A new agent asks the restorer for its modules at start
  (`take_restorer/0`), and the restorer then exits. Each module still loaded as that copy
  becomes the agent's own instrumented module, pending restore: DEBUG_INFO lists it in
  `pending` with `op => restore`, a breakpoint set there uses the copy at once, and the
  tick retries the restore while none is set. A detach of that agent starts a new
  restorer.
- **Telling the user.** `ide-debug` keeps the DETACH answer's `pending` names
  (`DebugSnapshot::left_instrumented`, cleared at the next attach). The Debug view's
  Detached state names them: "Shop.Worker keeps the debugger's copy for now: a process
  still runs its original code, and the original comes back as soon as it leaves it (no
  process is stopped)". Before, it said "the original modules are back" in every case.
- A repeated pending restore with the same blocking processes sends no new
  INSTRUMENT_PENDING event (before: one a second for as long as the loop lived).

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::a_module_left_instrumented_at_detach_is_taken_over_and_restored`
  (OTP 29.2, `+D`). `Rules.Loopy` has a spawned `receive` loop. Set and clear a breakpoint
  (the restore is `pending`), then detach (`pending => [Rules.Loopy]`).
  - The next session lists the module pending restore, and the breakpoint is verified and
    stops.
  - 32 s later the copy is still loaded. When the loop ends, the disk code is back within
    0.2–1.1 s.
  - The agent is killed while a new loop runs the original code. The next agent adopts the
    copy by its mark, it stops there, and once the loop ends its tick restores the disk
    code.
  - **Main:** the second session's breakpoint was `unverified`, `stale_beam`. The disk
    code never came back after the loop ended 32 s after the detach. The killed-agent part
    could not start, because the module was still the old copy.
- `ide-debug/tests/session.rs::detach_names_the_modules_it_left_instrumented` and
  `ide-ui` `debug_ui::panel::tests::detached_names_the_modules_left_instrumented`.

## Consequences
- A module can stay instrumented after detach for as long as a process runs its original
  code. It is still the user's code with breakable lines, all off. The Detached state and
  the log say so.
- After an agent is killed (no detach), a marked copy nobody sets a breakpoint in again
  stays loaded until the VM restarts. Scanning every loaded module for the mark at start
  would cost each attach a walk of `code:all_loaded/0`, so it is not done (known
  limitation).
- `docs/debug-protocol.md`: the `stale_beam` reason excludes the engine's own marked copy,
  and DEBUG_INFO's `pending` can list modules taken over from a detach.

## How to overrule
Drop the mark (remove `mark_forms/2` and the `marked/1` branch of `read/2`), or give the
restorer a deadline again (`?RESTORE_FULL_MS` as a limit). Keep "never purge".
