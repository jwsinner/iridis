# 0535 — How DBG-03 measures `debug.break` and `debug.step`

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-03, under spec §13.0 · **Tickets:** DBG-03 · **Related:** ADRs 0430, 0494

## Context
ADR 0494 defines the budgets. `debug.break` runs from the hit (the event's `t_hit`, VM
clock, same host) until the IDE has decoded the STOPPED into the model and requested a
redraw: p95 ≤ 10 ms. `debug.step` runs from the step command leaving the IDE until the
next STOPPED is decoded and a redraw requested: p95 ≤ 15 ms. Both are on `phoenix`, with a
host release build. Stepping requests arrive with DBG-04, and the GUI driver with DBG-10.

## Decision
- **Gated test:** `crates/ide-debug/tests/session_elixir.rs`, with `IRIDIS_ELIXIR_TESTS=1`
  on an OTP 29 cell and a copy of `fixtures/phoenix` built with `HEX_OFFLINE=1`. Run with
  `cargo test --release … --test-threads=1`. Budgets are asserted only in a release build.
- **debug.break:** breakpoint at `ProductController.index/2` line 7, hit by a real
  `GET /api/products`. The endpoint is the first `notify` (redraw request) at or after the
  stop's `model_ns`. Also reported: t_hit → model, and lane pop → model (decode and
  apply).
- **debug.step (until DBG-04):** stopped at line 7 with a breakpoint at line 9, then
  `resume` (CONTINUE). That is a step over line 7, the same path the spike measured,
  including `Catalog.list_products/0`. From the call to the redraw request for the stop
  at 9.
  - Also reported, closer to DBG-04's design (ADR 0492: steps are process-scoped
    temporary breakpoints): a breakpoint at Catalog line 27 scoped to the stopped
    process, set and resumed in one pipelined burst ("step into").
- **Frame-tick wait:** a 60 Hz thread loads the snapshot each tick, as a GPUI frame would.
  The wait is from the redraw request to the first tick that shows the stop. It is
  reported beside the budgets, not budgeted (ADR 0430).
- **Load:** the 1/5/15-minute load average is printed with the results. Runs are repeated
  and medians reported in `docs/perf/dbg-03-session.md`.

## How to overrule
DBG-10 replaces this with a perf-e2e scenario, as ADR 0494 plans.
