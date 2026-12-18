# 0272 — The RUN dock and Mix commands through the job queue (C-05 GUI steps 3, 5, 8, 9)

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase D GUI, under spec §13.0 · **Tickets:** C-05 GUI (crates/ide-mix/README.md "GUI integration for C-05" steps 3, 5, 8, 9), D-02 GUI ("queued/waiting states in the test dock", Stop)

## Context
C-05's core (ADRs 0170–0172) serialises every Mix job per build root and reports Queued,
Running, Waiting for Mix (another OS process holds the build lock) and Finished with a record.
Its README lists the GUI steps; steps 1, 2, 4, 6 and 7 were done with C-04 and the Phase D
core. Left: palette Mix commands (3), the run dock (5), warm-on-open (8) and the perf audit (9).
Test runs (D-02) need the same dock: the user must see that a test run is queued behind a
compile or waiting for a terminal's `mix` before the first result.

## Research
- `JobHandle` already has `state()`, `output(since)` (bounded ring with a `Truncation`), and
  `record()`; `JobQueue::user_work_running()` says whether Expert is yielding.
- Test runs are `TestJob`s (ide-exunit) holding a queue reservation; their state comes from
  the run driver (ADR 0270), not from a `JobHandle`.
- Output of a 5,000-test run is ~1 MiB of console text; laying it all out per frame costs
  tens of ms. GPUI's `uniform_list` (Apache-2.0, already used by the navigator) lays out only
  the visible rows of equal height.
- C-08 (warm-on-open) is not built; there is nothing to submit with `Origin::WarmOnOpen` yet.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One RUN dock tab: list of the session's test runs and Mix jobs (newest first, the last 24 test runs and 24 Mix jobs listed; the parsed results and console of the last 8 finished test runs kept for failure views) + detail of the selected one; a 100 ms ticker polls `JobHandle` output/state only while a Mix job is active; output drawn by `uniform_list` over a line index rebuilt only when the output changed** | Idle: no timer; streaming: one index rebuild per tick, visible lines only | Exact argv (copyable), cwd, build root, state, elapsed, counts, Stop/Cancel, record, output in one place | One dock for every kind of run; "Waiting for Mix (the build directory held by process N)" stays until Resumed/Finished | Polling (not `subscribe`) adds ≤ 100 ms to state changes of Mix jobs |
| B. Subscribe to `queue.subscribe()` on a thread and push every event | Immediate states | Same | Same | One more thread and channel per window; events for test jobs arrive twice (driver + queue) |
| C. Separate panels for test runs and Mix jobs | — | Two places to look for "why is my test waiting" | Duplicated chrome | The waiting reason (a compile) lives in the other panel |

## Decision
Option A, in `exunit_ui/dock.rs` (bottom panel tab **RUN**, " ●" while something runs).

- **Rows:** icon by state, title, short state; newest first.
- **Detail:** `$ <command>` monospace with **Copy** and **Stop**/**Cancel** (queued: Cancel
  withdraws it, `JobHandle::cancel`; running test: the runner's cancel; a cancelled run is
  never shown as passed); "in <cwd> · build root <dir>"; state · elapsed · live counts · seed;
  the finished record: exit or signal, duration, queue wait, Mix lock wait when non-zero,
  toolchain, `MIX_ENV`, and the *names* of the environment variables set (never values);
  retained output with "[... N bytes of earlier output truncated ...]" as its first line when truncated; the view follows the end unless
  the user scrolled up.
- **Expert yields:** while `user_work_running() > 0` the dock shows "Expert yields to your
  build: completions and diagnostics may be slower until it ends.", and the status bar's
  tests item appends "· Expert yields to your build".
- **Mix commands (step 3):** palette "Mix: Compile", "Mix: Get Dependencies", "Mix: Run Task…"
  (a dialog: task and arguments, split like a shell without expansion; `compile`, `deps.get`,
  `deps.compile`, `format`, `test` map to their kinds, others to `JobKind::Task`) →
  `queue.submit(token, toolchain, JobRequest::new(kind, root).origin(Origin::User)
  .source_version(saves))`, `.build_path(..)` only when the probe reports a non-default build
  path, `.cwd(child).app(name)` when the active file is in an umbrella child. With unsaved
  files the user is offered **Save All and Run** / **Run Without Saving** / **Cancel** first
  (§8.4); test runs use the same prompt. Untrusted: disabled with "Trust this folder to run
  project code" (step 6, ADR 0135).
- **Warm-on-open (step 8):** skipped: C-08 is not built, nothing submits with
  `Origin::WarmOnOpen`. When it lands it needs no dock change (its jobs list like any other).
- **Perf audit (step 9):** `perf::mark` and the exit check call `job_queue().scan_audit()`
  before the trace is written when the phase is one of `IRIDIS_TRACE_EXIT_AFTER`'s, so
  `compile.redundant` counts compiles that bypassed the queue (measured: 0 on every scenario).

## Reasoning
1. **Performance.** Nothing runs while the dock is idle; streaming output costs one line-index
   rebuild per 100 ms tick and the layout of ~30 visible lines, whatever the output size
   (bounded by the queue's ring and a 256 KiB tail per test run). Polling avoids a second
   event path for test jobs, whose events already arrive through the run driver.
2. **Developer experience.** The exact command, where it runs, what it waits for and why, and
   what it did afterwards (exit, waits, toolchain, env names) are in one panel; Copy gives the
   command to paste in a terminal.
3. **UI polish.** One list for everything that runs, compact two-line header, a truncation line
   instead of silently missing output, no jump to the end while the user reads.

## Consequences
- A Mix job's state shows up to 100 ms late; test runs are immediate (driver wake-ups).
- Only the last 24 test runs and 24 Mix jobs are listed per session; older finished ones drop
  off the list (their output is freed); failure views of a run need it among the last 8.
- C-08 should add its jobs with `Origin::WarmOnOpen` and nothing else.

## How to overrule
Replace the ticker with a `queue.subscribe()` forwarder (option B) in `RunDock::add_mix`, or
split the list by kind (option C).
