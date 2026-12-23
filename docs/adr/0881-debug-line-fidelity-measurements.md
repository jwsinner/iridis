# 0881 — Line fidelity measurements: `debug.instrument` holds; no budget change

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0494, 0870, 0873

## Context
`debug.instrument` (p95 ≤ 100 ms, `perf/budgets.toml`; ADR 0494) covers arming a
breakpoint in a module that is not instrumented yet: read the chunk, rewrite, compile,
load. The line pass runs inside it.

## Measurements
Machine: the shared Linux development machine (i7-11850H, 16 threads), Elixir 1.20.5 on
OTP 29.2, release builds.

- **Paired `debug.instrument`** (`crates/ide-runtime/tests/debug_elixir.rs`
  `debug_instrument_budget_on_phoenix`: the first `def` line of each of 11 fixture modules,
  5 rounds, 55 samples a run), main (35337cc) and this branch built in separate target
  directories, 6 alternating pairs, order swapped each round, load 11–23:

  | | p50 per run (ms) | p95 per run (ms) | median p50 | median p95 |
  |---|---|---|---|---|
  | main | 13.7, 11.9, 17.9, 10.1, 9.8, 11.5 | 62.4, 51.5, 86.1, 51.0, 47.8, 47.0 | 11.7 | 51.2 |
  | branch | 9.4, 12.5, 12.2, 11.6, 10.2, 9.1 | 48.9, 63.6, 54.0, 52.2, 47.8, 47.4 | 10.9 | 50.5 |

  Paired differences (branch − main): p50 median −1.0 ms, p95 median +0.2 ms. The pass
  is below the host's noise; both are half the budget.
- **The pass alone** (`lines_us` in the analysis, warm, per module): `Shop.Catalog` 0.17 ms,
  `Shop.Catalog.Product` 0.7 ms (4-stage pipeline), `ShopWeb.ProductController` 0.9 ms,
  `ShopWeb.CoreComponents` 3.4 ms (19 heads, 29 stages; its compile is 88 ms); the lab
  module of every construct 0.6 ms. The first call in a fresh VM pays ~6 ms of code
  loading; the helper loads `iridis_dbg_lines` at boot, so the agent does not.
- **Source parse** (literal bodies only, ADR 0873): 0.2–1 ms per project file, 5–21 ms for a
  3,000-line file; the four modules above needed none (no literal body: `bodies: 0`).
- **Line table** (`{lines, M}`, two modules instrumented first): 120–190 ms in the gated
  test, mostly the two instruments under load.

## Decision
No budget change and no protected-file change. `debug.instrument` keeps its p95 ≤ 100 ms.

## Consequences
- Re-measure on an unshared host in the hardening window (load 11–23 here).

## How to overrule
Add a `debug.lines` budget for the pass if a project shows it above a few ms.
