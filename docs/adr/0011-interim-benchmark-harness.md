# 0011 — Interim benchmark harness for A-10: example binary with percentiles

**Status:** accepted (interim until A-02)  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-10, A-02

## Context
A-10 must report `index.reparse` p95 and achieved ÷ floor. A-02 (performance harness) owns
the long-term choice of benchmark tooling and is not done yet.

## Research
- criterion reports means and confidence intervals, not p95; it adds ~40 crates to build.
- Budgets in `perf/budgets.toml` are percentiles, so a percentile report is what is needed.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. `examples/bench_index.rs` and `examples/corpus.rs`: warm-up, N samples, p50/p95/p99, PASS/FAIL against the budget | Measures exactly the budgeted percentile | `cargo run --release --example ...`; no new deps | — | Not statistically compared base vs head (A-02's job) |
| B. criterion benches | Means, not percentiles | Familiar; heavier build | — | Disk and build time |
| C. Wait for A-02 | — | Blocks the ticket's acceptance | — | — |

## Decision
Option A now; A-02 can wrap these scenarios in its harness.

## Reasoning
Performance: reports the budgeted statistic directly. DevX: zero dependencies, fast builds.

## Consequences
A-02 should absorb these scenarios (reparse 3k/50k, extraction, highlight window, cold index
vs floor) into its Callgrind and wall-clock jobs.

## How to overrule
Port the closures in `bench_index.rs` to criterion `bench_function`s.
