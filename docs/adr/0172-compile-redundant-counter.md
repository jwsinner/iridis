# 0172 — `compile.redundant`: what counts, where it is counted, how the harness reports it

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-05, under spec §13.0 · **Tickets:** C-05 (T5; used by A-13's perf-e2e and every later GUI scenario)

## Context
T5 says the IDE never compiles behind the user's back. `perf/budgets.toml` already holds
`compile.redundant` with fixture `e2e-suite`, unit `count` and threshold `0.0`. Until now nothing
produced the metric. C-05 adds the job queue (ADR 0170), which is the one place IDE-started Mix
work passes through, so it is where the counter lives. ADR 0131 and ADR 0011 make
`ide_proc::Supervisor` the only spawner, and its bounded audit log (`Supervisor::audit`)
records every spawn's argv and run ID.

## Research
- **Which spawns compile the project.** `mix` with no task runs `mix run`. `compile`, `test`, `run`,
  `phx.server`, `release`, `escript.build`, `docs` and the rest compile first. `deps.get`,
  `deps.update`, `deps.unlock`, `deps.tree`, `deps.clean`, `clean`, `new`, `phx.new*`,
  `archive.*`, `hex.*` and `local.*` do not. Two depend on their arguments. `mix format` runs
  `compile` when a formatter plugin is not loaded yet, which is the case in every Phoenix
  project (`Phoenix.LiveView.HTMLFormatter`), unless it is given `--no-compile` (`format.ex`,
  `plugin_loader/2`). `mix help app:<name>` compiles the project to find the application. `iex -S mix` and `elixir -S mix` run a
  Mix task, the default being `run`. Checked against the task modules in Elixir 1.20.5's `lib/mix/lib/mix/tasks`
  (Apache-2.0; behaviour only). `jobs::classify::compile_task` turns argv into "compiles
  the project as task X" or "does not". On Windows it matches `mix.bat`, `mix.cmd`, `mix.exe`
  and `mix.ps1`, case-insensitively, splitting paths on `/` and `\`.
- **What Expert does.** Expert builds the project inside its own engine VM, into its own
  build directory (`.expert/build`, seen on the Phoenix fixture). Its build progress reports
  `mix local.hex`, `mix local.rebar` and `mix deps.get` steps before `Compiling`. Whether
  those run inside the engine VM or as processes, they belong to Expert's tree, not to our
  `Supervisor`, so the audit never sees them. They do not write the user's `_build`.
- **Where the counter is read.** `xtask perf-e2e` reads one Chrome-trace file per run, using
  `ide_perf::mark(Phase)` instants. A count is a new shape: the existing metrics are durations
  between two events.

## Alternatives

### D1. What is "redundant"

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Any compile the IDE starts with `Origin::Ide`, plus any project compile in the supervisor's audit that went through neither `submit` nor a `reserve` attach. `User` and `WarmOnOpen` are not counted** | No cost on the spawn path beyond one branch | One definition, checked in one crate | — | Expert's in-VM builds are not counted, which is right: they are Expert's own index, not the user's `_build` |
| B. Count only `Origin::Ide` jobs | Same | A component that spawns `mix compile` itself, bypassing the queue, goes unseen | — | Misses the bug T5 most needs to catch |
| C. Compare build-artefact mtimes before and after the suite | One tree walk per run | Catches everything, but says nothing about *who* compiled | — | Noisy: the user's own compiles touch the same files |

### D2. How the harness reports it

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Each counted compile marks `Phase::CompileRedundant` (`job.compile_redundant`). `perf-e2e` counts those instants over every run, warm-ups included, and reports one metric for the pseudo-scenario `suite` with fixture `e2e-suite`** | One instant event per offence: none in a clean run | Reuses the trace plumbing (no new file or env var) and the existing budget entry, so no protected file changes | Shows in the results table as `suite (N runs)` | A scenario that never starts the queue reports 0 trivially (see Consequences) |
| B. A separate counters file written by the app at exit | Same | New env var and file format | — | Lost when the app is killed at a timeout, just as the trace is |
| C. A new `[[scenario]]` in `perf/e2e.toml` | — | Protected file; and the counter is a suite-wide property, not one scenario's | — | — |

## Decision
D1 A and D2 A.
- `JobQueue` counts `Origin::Ide` compiles when they start (`Counters::compile_redundant`).
  `JobQueue::scan_audit()` classifies the finished audit records the queue did not start
  and no reservation attached, and counts and marks the compiles among them.
- A perf build must call `scan_audit()` before writing its trace (step 9 of the GUI
  checklist in `crates/ide-mix/README.md`).
- `xtask/src/perf/e2e.rs` holds `SUITE_COUNTERS`, which maps `compile.redundant` to
  `job.compile_redundant`, and checks the sum against the budget, which is already in
  `perf/budgets.toml`.
- No protected file changes. `perf ratchet` skips thresholds ≤ 0, so the 0 budget is never
  "tightened".

Measured: `cargo xtask perf-e2e --scenario trace-demo --runs 3 --no-write` reports
`| suite (4 runs) | compile.redundant | 0 | … | 0 count | ok |`.

## Reasoning
1. **Performance.** The counter costs one branch per job start and one audit scan per perf
   run, with nothing on hot paths. A redundant compile costs the user seconds of CPU and a
   lock on `_build`. Catching it in CI is what makes T5 enforceable.
2. **Developer experience.** Contributors need nothing new: route Mix work through the queue
   and the counter stays 0. Spawning `mix` directly gets counted and named by run ID
   (`scan_audit` returns it). A fixed list of non-compiling tasks errs towards counting.
3. **UI polish.** None directly. The run dock shows `Origin` so a user can see who started
   a job.

## Consequences
- Until the GUI routes its Mix work through the queue and calls `scan_audit` (checklist
  steps 3, 4 and 9), every GUI scenario reports 0 trivially. The number becomes meaningful
  with that integration.
- A task outside the non-compiling list counts as compiling. That includes custom tasks that don't
  compile, if the IDE started them with `Origin::Ide`. The fix is to add them to
  `classify::NON_COMPILING` or start them as `User`.
- The audit log is bounded (ADR 0011). A run with more spawns than the log holds between scans
  can miss records, so scan at least once per scenario run.

## How to overrule
Count only queue jobs: drop the `scan_audit` call. Different reporting: change
`SUITE_COUNTERS` (xtask) or have the app emit a different event. The budget entry stays.
