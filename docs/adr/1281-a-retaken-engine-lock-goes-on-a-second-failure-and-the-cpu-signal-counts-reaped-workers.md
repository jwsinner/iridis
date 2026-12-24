# 1281 — A retaken engine lock goes on a second failure, and the CPU signal counts reaped workers

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AA, under spec §13.0 · **Tickets:** hardening AA (review of batches X and Y, findings 3 and 4) · **Amends:** ADRs 1260, 1261 · **Related:** ADRs 1082, 1232

## Context
Two gaps in ADR 1260's engine lock, found by an independent review:

1. **A retaken lock stayed held after the restart failed too.** `check_engine_failure`
   reports a failure once per process (ADR 1261) and returned early when one had been
   reported, before letting the lock go. After a failed engine, Expert starts its engine
   again and the session takes the lock again (ADR 1260); when that start failed too, the
   lock stayed until the quiet time (`QUIET_MAX`, 120 s) or the start's progress ended, and
   every other window waited for it, once per failed restart.
2. **A falling CPU total read as idle.** The lock's "is the start still moving" sample sums
   `utime + stime` from `/proc/<pid>/stat` over the processes alive at each sample
   (`watchdog::cpu_time`). A worker that ended between two samples (an `elixir` build
   script, a `cc` for a NIF) took its time out of the sum, the total fell, and
   `saturating_sub` read it as 0: idle. A busy multi-process build could lose the lock.

## Decision
1. A failure line lets the held lock go every time; only the report (`EngineFailed`) stays
   once per process.
2. `cpu_time` adds each process's reaped children (`cutime`, `cstime`, fields 16 and 17,
   signed, a negative value read as 0). A worker reaped by a process in the tree keeps its
   time in the sum through its parent, so the total does not fall.
3. `engine::busy` counts a falling total as busy. It still falls when a worker ends before
   it is reaped, or its parent is outside the tree; a fall is never an idle Expert.
   `HOLD_MAX` stays the outer bound.

The watchdog's "kept a core busy with nothing in progress" verdict reads the same sum: with
reaped children it measures the whole tree's work more exactly; a falling total there still
reads as not busy (the safe direction for that verdict).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Release on every failure line; children's times and a falling total is busy (chosen)** | Two more fields parsed per process per sample | Other windows go ahead at the failure; a multi-process build keeps the lock | — | A transient short process list reads as busy: the lock is held longer, up to `HOLD_MAX` |
| B. Children's times only | Same | A worker whose parent is outside the tree or not yet reaping still reads idle | — | — |
| C. A falling total is busy only | Same | A sample after the fall with a stable lower total reads correctly; the one at the fall is saved | — | Under-counts the next interval's work when a worker's time is lost |
| D. Remember every pid's last time and add the ones that vanished | A map per sample | Exact | — | More state for the same verdict |
| E. Leave it | — | Up to 2 min per failed restart; a build can lose the lock and race | — | — |

## Tests
- `crates/ide-lsp/src/tests.rs::a_second_failed_engine_start_lets_the_retaken_lock_go`
  (fake server, quiet time 30 s): the first start fails, the restart takes the lock again
  and fails too; a second session starts within 3 s and the failure is not reported again.
  **Main:** failed, "timed out waiting for ready".
- `crates/ide-lsp/src/engine.rs::tests::a_falling_cpu_total_is_busy`. **Main:** failed at
  "a worker ended between samples".
- `crates/ide-lsp/src/watchdog.rs::tests::stat_ticks_count_reaped_children` (a `stat` line
  with `) ` in the command name, a negative child time, short and garbage lines). **Main's
  sum** (fields 14 and 15 only, the same parser): failed, `left: Some(300)`,
  `right: Some(1800)`.
