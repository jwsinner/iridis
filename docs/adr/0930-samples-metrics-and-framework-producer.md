# 0930 — perf-e2e "samples" metrics, and the producer for the framework budgets

**Status:** accepted (the harness change and the producer). The scenario, the two budgets Lead note (2026-12-23, batch A merge): the proposed `perf/e2e.toml`, `perf/budgets.toml` and `fixtures/manifest.toml` changes were applied as written.
and the manifest change below are proposals for the lead: `perf/*.toml` and
`fixtures/manifest.toml` are protected.
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** hardening A item 1, C-23 · **Related:** ADRs 0346, 0890, 0907, 0931

## Context
ADR 0907 proposed `framework.build` (p95 ≤ 100 ms) and `framework.rebuild` (p95 ≤ 10 ms)
on phoenix-with-deps. The lead held them back because nothing measured them: "a budget
nothing measures would only look like a guarantee". The measurement already exists as
`ide-index`'s `framework_report` example. It times `FrameworkFacts::build` from nothing
and an unchanged rebuild `--runs` times and prints a median. What was missing was a way
for `cargo xtask perf-e2e` to read those numbers.

perf-e2e turns trace spans into metrics (`from`/`to` events in the trace). A timing taken
inside a program that has no trace, such as an example, or a figure that is not one span
(a frame's work, a chunk's latency), had no way in. The graph (E-06) and log-flood (O-01)
drivers have the same problem (ADR 0931).

## Decision
- **Samples metrics** (`xtask/src/perf/e2e.rs`). A metric with `samples = true` takes its
  values from a JSON file that the program writes itself. The scenario's `samples_env`
  names the variable through which the harness passes the file's path (`<run dir>/run-<i>.samples.json`,
  deleted before each run). The format is `{"metrics": {"<name>": number | [numbers]}}`,
  in ms, and other keys are ignored. The values of all measured runs are **pooled**, and the
  budget's percentile is taken over the pool. Warm-up runs are not counted.
  - A samples metric has no `from`, `to`, `split` or `toolchain`. A trace metric needs
    `from` and `to`. `exit_after` may be empty only when every metric is a samples
    metric. In that case the program exits by itself, and the trace is optional. These
    rules are checked when the file loads.
  - Env values may use `{root}` (the repository) and `{project}` (the run's project path).
  - Tests: `samples_metrics_need_no_trace_and_a_samples_file`,
    `reads_samples_as_a_number_or_a_list`, `env_values_expand_the_project_and_the_root`
    (xtask 73 → 76).
- **The producer.** With `IRIDIS_PERF_SAMPLES=<file>`, `framework_report` writes every cold
  build and every rebuild timing (not just the median). The writing happens after the timed
  loop, so it is not timed. The printout also gains a p95.
- **The budgets stay as ADR 0907 proposed:** 100 ms and 10 ms. My measurements below do
  not argue for other values.

## Measurements
Release build, phoenix-with-deps (hexpm 3403e0a, 156 deps), `--runs 20`, on a shared host.
- **Paired direct runs, main 21ab1b6 vs this branch.** 10 pairs, order alternating, load
  14–17.
  - Cold build median per run: main 41.8–46.8 ms (mean 43.9); branch 43.2–52.3 ms
    (mean 45.7). Branch p95 per run: 46–65 ms.
  - Rebuild median per run: main 4.7–5.3 ms; branch 4.9–5.7 ms. Branch p95 per run:
    5.3–9.8 ms.
  - The timed code (`FrameworkFacts`, `ide-index`'s library) is the same on both sides. The
    example only adds a file write after the loop. The 4% gap is noise or binary layout:
    it changes sign between pairs.
- **perf-e2e trial** (`--scenarios-file` with the scenario below, 5 runs + 1 warm-up, 100
  samples each). At load 15–18 it measured `framework.build` p50 100.7 / p95 126.5 ms and
  `framework.rebuild` p50 9.7 / p95 12.8 ms. That is about twice the direct runs. Each
  perf-e2e run also builds the example and starts a fresh process at that load, so the
  first iterations of each run pay for cold caches. Under that load the 100 and 10 ms
  budgets fail. A second trial with the example already built (load 16–17) measured
  `framework.build` p50 53.5 / p95 76.8 ms and `framework.rebuild` p50 6.0 / p95 8.3 ms:
  both within budget.
- **So:** on an unshared reference machine the budgets leave about 2× headroom over the
  direct runs (median ~44 ms and ~5 ms). On this shared host the trial can exceed them at
  load ≥ 15. Lowering them would make them flaky, and raising them would hide a 2×
  regression. They stay at 100 and 10.

## Proposals for the lead (protected files, not edited)
**`perf/e2e.toml`**: add this scenario. It is tested with
`cargo xtask perf-e2e --scenarios-file <file> --scenario framework-phoenix --no-write`.

```toml
# ---- Phoenix and Ecto framework facts (C-23, ADRs 0890, 0907, 0930) -----------------------
# ide-index's framework_report example on phoenix-with-deps (a fetched fixture; skipped
# with a note when it is not fetched): each run builds the facts --runs times from nothing
# (FrameworkFacts::build with no previous facts) and rebuilds each with nothing changed
# (stat and reuse only), and writes every timing to IRIDIS_PERF_SAMPLES. The measured
# runs' samples are pooled (ADR 0930). Release build, no display.
[[scenario]]
name = "framework-phoenix"
description = "framework facts: cold build and unchanged rebuild of phoenix-with-deps (FrameworkFacts::build)"
package = "ide-index"
example = "framework_report"
args = ["{project}", "--runs", "20"]
fixture_project = "phoenix-with-deps"
samples_env = "IRIDIS_PERF_SAMPLES"
fixture = "phoenix-with-deps"
runs = 5
warmup = 1
timeout_s = 120

[[scenario.metric]]
name = "framework.build"
samples = true

[[scenario.metric]]
name = "framework.rebuild"
samples = true
```

**`perf/budgets.toml`**: add the two budgets (ADR 0907's values, with the producer named):

```toml
# Phoenix and Ecto framework facts (C-23, ADRs 0890, 0907, 0930), release build, 4 index
# threads: FrameworkFacts::build from nothing on phoenix-with-deps, pooled over the
# framework-phoenix scenario's 5 runs of 20 builds. Paired direct runs measured a median of
# 41.8-52.3 ms per run on a shared host at load 14-17.
[[budget]]
metric = "framework.build"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 100.0

# Same scenario: a rebuild with nothing changed (stat and reuse only). Measured median
# 4.7-5.7 ms per run, p95 5.3-9.8 ms.
[[budget]]
metric = "framework.rebuild"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 10.0
```

**`fixtures/manifest.toml`**, the `phoenix-with-deps` entry: append both metrics to its
budgets list (`produced_by` names how the fixture is made, so it stays):

```toml
budgets = ["index.cold", "fs.walk", "search.quickopen", "search.project", "mem.idle", "index.open_cached", "open.warm", "app.browser.cold", "refactor.preview", "soak.rss_slope", "soak.fds_slope", "soak.threads_slope", "soak.extra_procs", "framework.build", "framework.rebuild"]
```

`cargo xtask perf check-budgets` checks that every budget's fixture lists it, so the
budgets and the manifest line must land together.

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Samples file written by the program (chosen)** | no tracing in the measured loop; each sample is the program's own timing | one small JSON file; works for examples and GUI drivers alike | n/a |
| Trace spans in `FrameworkFacts::build` and `from`/`to` metrics | a span per build in library code | needs `ide-perf` in `ide-index`'s build path, and one span pair per sample | n/a |
| A dedicated `xtask perf framework` step parsing the printout | same as chosen | a second harness to maintain; output parsing is brittle | n/a |
| A criterion bench | statistically nicer | not tied to budgets or fixtures; a new dependency | n/a |

## Consequences
- Any driver that already measures inside the app (graph, log flood) can feed a budget
  through perf-e2e without adding a trace span per sample (ADR 0931).
- A samples scenario still records the renderer and event counts when a trace exists.
- The budgets can fail on this shared host at load ≥ 15 (one of two trials did). They are meant for the reference
  machine (spec §13), like the other shared-host caveats in `perf/budgets.toml`.
