# 0494 — Proposed `debug.*` budgets: break, step, instrument, idle overhead

**Status:** accepted; the lead applied the `perf/budgets.toml` text and listed the four metrics on the `phoenix` fixture at the DBG-01 merge (2026-12-19).
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-01, under spec §13.0 · **Tickets:** DBG-01, DBG-03, DBG-04, DBG-09, DBG-10

## Context
DBG-01 must propose budgets for break-to-UI latency, step latency and overhead with no
breakpoints. The spike's numbers are in `docs/perf/dbg-01-spike.md`. They were measured on
the Phoenix fixture, OTP 29.2, with three runs of 50 rounds at load 11–13:

- hit → client: p50 0.20–0.23 ms, p95 0.31–0.39 ms;
- step over → next stop: p50 0.85–0.93 ms, p95 0.97–2.09 ms;
- arming a breakpoint in a project module (recompile + load): median 5.8 ms, p95 29 ms,
  max 39 ms;
- `+D` + agent, no breakpoints: within noise both on requests (1,435 vs 1,454 req/s median)
  and on CPU-bound microbenchmarks (±1.4%).

The host side (decode, model, redraw request) is not built yet. The GUI's wait for GPUI's
frame tick is reported beside the work, not budgeted, as in ADR 0430.

## Alternatives

**A. Four budgets on `phoenix`:**

| Budget | Threshold | Headroom over the agent-side p95 |
|---|---|---|
| `debug.break` | p95 ≤ 10 ms | ~25× |
| `debug.step` | p95 ≤ 15 ms | ~7× |
| `debug.instrument` | p95 ≤ 100 ms | ~3× |
| `debug.idle_overhead` | ≤ 1.05× floor | — |

- **Performance:**
  - The headroom over the agent-side p95 leaves room for host decode and variable previews.
  - The 1.05× floor on `debug.idle_overhead` is tight enough to catch a regression to
    "instrument everything".
- **Developer experience:** each budget is one number a gated test or perf-e2e can read.
- **UI polish:** a stop or a step drawn within one frame after the tick is perceived as
  instant.
- **Other risks:** `debug.idle_overhead` needs two VM runs per sample.

**B. One end-to-end break-to-paint budget:**

- **Performance:** it mixes our work with GPUI's tick (U[0, 16.7 ms]).
- **Developer experience:** noisy.
- **Other risks:** ADR 0430 already showed this fails for the wrong reason.

**C. Budgets only on the agent side:**

- **Performance:** misses host regressions.

## Decision
**A.** The exact text to append to `perf/budgets.toml`:

```toml
# Debugger (DBG-00; ADRs 0491-0494). A process hits an enabled line breakpoint -> the IDE
# has decoded the STOPPED event (pid, frames, the top frame's Elixir-named variable
# previews) into the debug model and requested a redraw. Host release build; phoenix
# fixture, a controller action hit by a real HTTP request; measured from the event's
# t_hit (VM clock, same host). DBG-01 spike, agent -> client socket: p50 0.20-0.23 ms,
# p95 0.31-0.39 ms. The wait for GPUI's frame tick is reported beside it, not budgeted
# (ADR 0430).
[[budget]]
metric = "debug.break"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 10.0
floor = 0.2

# Step over: the step command leaves the IDE -> the next STOPPED event is decoded into
# the model (same endpoint as debug.break). Includes the stepped line's own work
# (spike: Catalog.list_products/0 via an Agent call). DBG-01 spike: p50 0.85-0.93 ms,
# p95 0.97-2.09 ms.
[[budget]]
metric = "debug.step"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 15.0

# Arming a breakpoint in a module that is not instrumented yet: the request leaves the
# IDE -> BREAKPOINT_RESOLVED (verified) is decoded; covers reading the debug chunk,
# recompiling with beam_debug_info and hot-loading (ADR 0492). Project modules of the
# phoenix fixture. DBG-01 spike, in the VM: median 5.8 ms, p95 29 ms, max 39 ms.
[[budget]]
metric = "debug.instrument"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 100.0

# No-breakpoint overhead: median request latency of GET /api/products (8 keep-alive
# connections, 10 s) on a VM the IDE started for debugging (+D, debug agent loaded and
# registered, no breakpoints, nothing instrumented), divided by the same VM started
# without +D and without the agent (the floor). Interleaved runs. DBG-01 spike: 0.98-1.02.
[[budget]]
metric = "debug.idle_overhead"
fixture = "phoenix"
unit = "x-floor"
threshold = 1.05
```

## Consequences
- **Who measures what:**
  - DBG-03 measures `debug.break` and `debug.step` in an `IRIDIS_ELIXIR_TESTS=1` gated test
    against the fixture.
  - DBG-10 moves both to a perf-e2e scenario with a GUI driver, as ADR 0346 did for the
    runtime.
  - DBG-02 measures `debug.instrument`.
  - DBG-09 measures `debug.idle_overhead`.
- **No manifest change.** The `phoenix` fixture already exists in `fixtures/manifest.toml`.
  The load generator needs no new fixture: it is Erlang in the test's own code, using the
  same keep-alive approach as `spikes/dbg-01/bench/httpload.erl`.
