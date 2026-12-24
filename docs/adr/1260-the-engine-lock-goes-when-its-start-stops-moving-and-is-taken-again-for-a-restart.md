# 1260 — The engine lock goes when its start stops moving, and is taken again when Expert starts its engine again

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Y, under spec §13.0 · **Tickets:** hardening Y (finding 1; review of batch V) · **Amends:** ADR 1232

## Context
ADR 1232 holds an advisory lock in Expert's cache folder from each Expert spawn until its
"Starting engine node" progress ends, a failure line appears, the process goes, or 10
minutes (`HOLD_MAX`) pass; a waiting session goes ahead after 10 minutes (`WAIT_MAX`). The
lock is per user, not per project. Two gaps:

1. **A start that hangs while Expert stays alive** (its engine node never answers, a
   bootstrap call that never returns) keeps the lock for the whole 10 minutes, and every
   other window and project says "Expert: waiting for another window" with no Expert.
2. **Expert starts its engine again inside the same process.** Read from Expert 0.2.6's
   release (`XPExpert.Project.Node`, decompiled from its debug info): on `{:nodedown, _}` it
   logs "The node has died. Restarting after deleting the build directory", deletes the
   project's versioned build folder and stops `:normal`; its supervisor starts it again,
   and `init/1` runs a new "[app] Starting engine node" progress: `EngineBuilds` (a build
   that failed before runs `build_engine.exs` again into the shared cache) and an engine
   node that boots from the shared `_build/prod_ns`. The lock was already gone by then, so
   that start raced another window's.

## Decision
1. **A held lock goes when its start stops moving** (`engine::QUIET_MAX`, 120 s): no
   `$/progress` from that Expert (begin, report or end of any work) and, where the CPU time
   is known (Linux, the `/proc` sum the watchdog already reads for Expert's process tree),
   its processes used less than 5 % of one core between two samples 10 s apart
   (`engine::busy`). A cold first build is silent in the protocol but busy, so it keeps the
   lock; a hung start is idle and quiet. Responses and log lines do not count: Expert
   answers "before engine … was initialized" at once while its start hangs. `HOLD_MAX` stays
   as the outer bound (a start busy in a loop). The watchdog's "looks stuck" verdict also
   lets it go.
2. **A later "Starting engine node" in the same Expert takes the lock again** if it is free
   (`try_take`, never waiting: Expert is already starting), with the same rules; if another
   session holds it, the session logs that this restart goes ahead without it.
3. The times are `engine::EngineTimes` in the session options (defaults as above), so the
   fake-server tests run them in milliseconds.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Release on no progress (protocol progress or CPU) for 120 s; retake on a new engine start (chosen)** | A 10 s CPU sample while the lock is held (a few `/proc` reads) | Other windows wait at most about 2 min for a hung start | — | Without CPU times (macOS, Windows), a cold build silent for over 2 min lets the lock go: the old race for that start only |
| B. Shorter `HOLD_MAX` (2 min) | — | A slow cold build (a few minutes on a slow machine) loses the lock and races | — | — |
| C. Count every message from Expert as progress | — | Expert keeps answering while its engine start hangs: never released | — | — |
| D. A heartbeat in the lock file, checked by the waiter | One write per sample | Also covers a holder whose whole Iridis is frozen | — | Older Iridis versions write none and would be treated as stale; more moving parts |
| E. Leave it (ADR 1232) | — | Up to 10 min with no Expert in every other window | — | — |

## Tests
- `crates/ide-lsp/src/tests.rs` (fake server, times shortened):
  - `a_hung_engine_start_lets_the_lock_go`: the first session's "Starting engine node"
    never ends and its CPU time stays flat; the second session starts within 4 s. **Main's
    rules** (quiet time not used): failed, "timed out waiting for ready".
  - `a_working_engine_start_keeps_the_lock`: busy CPU (no progress messages), and progress
    reports (no CPU time): the second session still waits past the quiet time, then starts
    when the first ends. Passes on main too (a guard for the fix).
  - `an_engine_restart_in_the_same_expert_takes_the_lock_again`: the first Expert's engine
    start ends, then a second one begins; the second session waits for it. **Main:**
    failed, "timed out waiting for the second session waits" (it was spawned at once).
- Gated, real Expert 0.2.6 from the local cache, `HEX_OFFLINE=1`:
  `crates/ide-lsp/tests/expert.rs::two_experts_build_one_engine_cache_in_turn` still
  passes (see the batch Y progress entry for the run).

## Upstream
Worth reporting to Expert (not filed: the GitHub rule is read-only), with ADR 1232's: an
engine node restart in the same process rebuilds and reboots from the shared cache folder
with nothing guarding it.
