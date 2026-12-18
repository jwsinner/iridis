# 0314 — Warm-on-open budgets: first run after warm-up ≤ 1.5 s, yield hand-over ≤ 500 ms on `phoenix` (proposal)

**Status:** accepted (lead applied both budgets and the phoenix manifest entry at merge; the `warm-phoenix` scenario waits for the C-08 GUI)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-08, under spec §13.0 · **Tickets:** C-08 (budget `ttw.s4`)

## Context
C-08 asks for the time to first run with warm-on-open on and off, measured with real
Elixir on a fixture, and for a budget if one is warranted. `ttw.s4` ("first test or app run
possible", `launch → run.first_runnable`) is the stage it serves, but `run.first_runnable`
marks the moment the run *can* start, not when it ends; warm-on-open changes how long the
first run *takes*. Nothing gates that today: a change that makes the warm job skip the
compile, compile the wrong environment or build path, or lose its place to a stale
build would not fail any budget.

Two numbers matter to the user (`docs/perf/c-08-c-13.md`):

1. **The first run after the warm-up finished.** On `phoenix` (deps fetched): a no-op
   `mix run` takes 0.45 s median warm, against 8.2 s cold (the compile it would otherwise
   do). This is the payoff of the whole feature.
2. **The hand-over when the user clicks during the warm compile** (ADR 0310): the time from
   the decision to stop the warm compile (at once for `Requeue`, at the bound for
   `Bounded`) to the user job's spawn. Measured 45 ms idle (gated test); at load
   average 5–55, 0.11 s median, 0.34 s p95 and 0.88 s max over 84 requeues (the example's
   `queue_wait` under `Requeue`).

## Speed-of-light analysis
```text
Operation:          (1) user clicks Run after the warm-up compiled _build/dev:
                    queue grant + spawn + `mix run` that finds nothing to compile
                    (2) a running warm compile is stopped for a user compile
Data volume:        (1) 24 compiled apps (23 deps + the project) checked by Mix;
                    0 files compiled
                    (2) one SIGTERM to the process group, BEAM `init:stop`, reap
Minimal work:       (1) IDE: a queue insert and one spawn (queue_wait reads 0.00 s,
                    < 5 ms); toolchain: BEAM boot 0.16–0.18 s (`elixir -e`) + Mix
                    project load and manifest checks ≈ 0.28 s
                    (2) IDE: < 1 ms (a channel send, a lock, a requeue); toolchain:
                    SIGTERM to BEAM shutdown and reap, most of the 45 ms idle
Hardware bounds:    i7-11850H, 16 threads; nothing is I/O bound (all in page cache)
Floor:              (1) ≈ 0.45 s, all of it toolchain (the warm `mix run` itself)
                    (2) ≈ 45 ms, all of it toolchain
Measured:           (1) 0.45 s median [0.44–1.28] over 10 runs (no Expert),
                    0.52–0.53 s with an Expert stand-in compiling at the same time
                    (2) 45 ms idle; 0.11 s median, 0.34 s p95, 0.88 s max over 84
                    requeues under load 5–55
Target:             (1) p95 <= 1500 ms: ~3x the floor, and far below the 8.2 s a
                    missing warm-up costs, so every way warm-on-open can silently fail
                    (no compile, wrong env, wrong build path, not started) fails it
                    (2) p95 <= 500 ms: ~10x the idle floor, ~1.5x the loaded p95;
                    fails if the stop waits for the full grace (2 s) or the queue
                    polls instead of reacting
```

Both budgets include toolchain time on purpose, unlike the `.ide` budgets (ADR 0111): the
work warm-on-open saves *is* toolchain work, and the IDE part of each is under 1 ms.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Two `ms` budgets on `phoenix`: `warm.first_run` p95 ≤ 1500, `warm.yield.handover` p95 ≤ 500** | Gates the payoff and the user-visible cost of yielding; both fail on the regressions that matter | Same harness (`warm_on_open` example) until the GUI scenario exists; same fixture as the Phoenix tests | The user sees "compiled" runs and a near-instant hand-over |
| B. A `ttw.s4` budget only (`launch → run.first_runnable`) | Does not see the compile at all: `first_runnable` fires before the run | No new marker | — |
| C. Ratio warm-on / warm-off ≤ 0.2 | Machine-independent | Needs a unit the schema lacks (`x-floor`/`x-ripgrep` only) and two runs per sample | — |
| D. `.ide`-only budgets | Measures < 1 ms of queue work; blind to the regression that matters | Fits ADR 0111 | — |
| E. No budget | — | — | Warm-on-open can silently stop helping |

## Proposal (exact text)
Append to `perf/budgets.toml` after the `compile.redundant` entry:

```toml
# First run after warm-on-open (C-08, ADRs 0310/0311/0314): the user starts `mix run` after
# the warm-up compiled _build/dev; queue grant to the run's exit, toolchain included (the
# work warm-on-open saves is toolchain work). Without the warm-up it is a cold compile
# (8.2 s on phoenix). Measured by `cargo run -p ide-mix --example warm_on_open --
# <phoenix with deps> <scratch> --delays 15 --modes on` ("wait") until the perf-e2e
# scenario `warm-phoenix` records `run.first_run_done`.
[[budget]]
metric = "warm.first_run"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 1500.0

# Hand-over to a user compile while a warm compile runs on its build root (C-08, ADR
# 0310): from the decision to stop the warm job to the user job's spawn (SIGTERM, BEAM
# shutdown, requeue). The example's "first run: queue_wait" with `--yield requeue
# --delays 4`; with `Bounded` the deliberate wait before the decision is not counted.
[[budget]]
metric = "warm.yield.handover"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 500.0
```

and set `budgets = ["warm.first_run", "warm.yield.handover"]` for `phoenix` in
`fixtures/manifest.toml` (it is `[]` today).

### Follow-up for the GUI lane (not a protected-file change now)
A perf-e2e scenario `warm-phoenix` in `perf/e2e.toml`, once the GUI wires C-08 (checklist in
`crates/ide-mix/README.md`): `IRIDIS_TRUST_FOR_PERF=1` plus an `IRIDIS_PERF_WARM=1` switch
that turns warm-on-open on for the session, waits for the warm report to finish, starts
`mix run` through the run dock and marks `run.first_run_start` / `run.first_run_done`
(new markers; proposed here, not yet in `ide-perf`). Metric `warm.first_run` from
`run.first_run_start` to `run.first_run_done`. The fixture needs its deps fetched (the
`phoenix` deps are not committed; a scenario prime step can run `mix deps.get` against a
local mirror, never hex.pm in CI).

## Reasoning
1. **Performance.** The first budget is the only one that sees whether warm-on-open does
   its job; the second keeps the price of yielding to the user small. Both have the
   floor as their basis and a margin for the shared machine's noise.
2. **Developer experience.** One example measures both today; the GUI scenario later
   replaces it without changing the metric names.
3. **UI polish.** These are the two moments the user notices: the instant first run and
   the build that starts at once when they click during a warm-up.

## How to overrule
Drop either `[[budget]]` block, or change the thresholds; the example keeps printing both.
