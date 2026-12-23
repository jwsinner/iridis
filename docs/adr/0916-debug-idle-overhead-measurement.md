# 0916 — `debug.idle_overhead`: how it is measured for DBG-09, and the result (holds, no budget change)

**Status:** accepted. Lead note (2026-12-23, DBG-09 merge): the metric change (median of the rounds' ratios, as `trace.overhead` does, ADR 0645) is accepted, and the budget itself is unchanged. Re-measure on a quiet host in the hardening window.
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0494, 0910, 0918

## Context
`perf/budgets.toml` defines `debug.idle_overhead` on `phoenix` (x-floor ≤ 1.05, ADR 0494):
the median latency of `GET /api/products` over 8 keep-alive connections for 10 s, on a VM
started for debugging (`+D`, agent loaded and registered, no breakpoints, nothing
instrumented), divided by the same VM started without `+D` and without the agent. DBG-09
makes the debuggable VM the default Run, so the budget now guards every Run.

## Decision
`crates/ide-debug/tests/running_app_elixir.rs` `idle_overhead_of_a_debuggable_launch`:

- **A (floor):** `mix phx.server` as Run starts it with the setting off — the runtime
  helper, no `+D`, no agent. This is exactly main's Run launch.
- **B:** the same with `+D` from `debug_launch` and the debug session attached (the agent
  started and registered with `erl_debugger`), no breakpoint.
- Both VMs run at once on different ports; after a 2 s warm-up each, bursts alternate
  A B B A per round, so drift in the host's load hits both alike. The load generator is
  Rust (8 keep-alive connections, per-request latency, median). A round's ratio is
  (B₁ + B₂) / (A₁ + A₂) of its burst medians; **the metric is the median of the rounds'
  ratios** (6 rounds by default), as for `trace.overhead` (ADR 0645). The ratio of the
  overall medians is printed too. The test asserts ≤ 1.05 in release builds.
  `IRIDIS_DBG09_ROUNDS` / `IRIDIS_DBG09_SECS` set rounds and burst length.
- The first version used the ratio of the overall medians over 3 rounds. On the shared
  host one stalled round decided it (run 4 below: 1.122 from rounds 0.886, 1.647, 1.020,
  at load 7 → 40), so it was changed to the median of the rounds' ratios.

Because A is main's Run launch, the A/B pairing in one run is the pairing against main
the measurement needs; a separate main build would measure the same floor.

## Measurements
Shared Linux development machine (i7-11850H, 16 threads), Elixir 1.20.5 / OTP 29.2,
release build, other agents' builds running (load 4–40):

| Run | Rounds | Host load | Median of round ratios | Ratio of overall medians | Per-round ratios |
|---|---|---|---|---|---|
| 1 | 3 | 4.6 → 18.9 | 0.992 | 0.994 | 0.929, 0.992, 1.374 |
| 2 (after merging main) | 3 | 20–26 | 0.939 | 1.003 | 1.520, 0.871, 0.939 |
| 3 | 6 | 12–29 | 0.978 | 0.981 | 0.996, 0.419, 0.438, 0.990, 0.966, 0.995 |
| 4 | 3 | 7 → 40 | 1.020 | 1.122 | 0.886, 1.647, 1.020 |
| 5 (final statistic) | 6 | 16–26 | **1.018** | 1.084 | 1.049, 0.992, 0.926, 0.678, 1.387, 1.044 |

One more run (the first full gated pass after merging main, old statistic) also failed
its assertion; its round numbers were not kept. Run 5's rounds 3–4 hit a stall (0.5–0.8 s
medians on both sides); its clean rounds give 0.926–1.049. On this host the measurement
cannot resolve differences below about ±5 %: what it shows is that `+D` with the engine
attached is not measurably slower than the floor, not a precise figure.

Run 3's rounds 1–2 hit a host stall (medians of 0.09–1.2 s on both sides, 8–40 req/s);
its four clean rounds give 0.966–0.996. Clean-round medians: A 5.5–7.2 ms, B 5.5–7.0 ms.
The spike (ADR 0494) measured 0.98–1.02.

## Decision on the budget
`debug.idle_overhead` holds: medians of the round ratios 0.94–1.02 x-floor against ≤ 1.05.
No budget change and no protected-file change.

## Alternatives
- **Floor = Run Plain (no helper).** Rejected: the budget is about the debugger; the
  helper is in both A and B as it is in every Run.
- **Sequential A then B.** Rejected: the host's load moves by a factor of 3 within minutes.

## Consequences
- Re-measure on an unshared host in the hardening window; the shared host's stalls make
  single rounds meaningless, so the median over rounds is the number.

## How to overrule
Change the test's rounds or the floor definition; the budget itself is the lead's.
