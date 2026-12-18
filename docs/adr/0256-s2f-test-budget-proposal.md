# 0256 — Proposed `s2f.test` IDE-overhead budget (perf/budgets.toml change for the lead)

**Status:** accepted (lead agent applied the budget and the `library` manifest entry, 2026-12-18)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase D core, under spec §13.0 · **Tickets:** D-04 (also D-02)

## Context
tickets.md §3.2: `s2f.test` runs from the save to "result of the selected test (or stale set)
is shown"; IDE overhead is gated, toolchain time is tracked (ADR 0111). D-04 asks for the
IDE overhead to be measured and a budget proposed with the exact TOML. perf-e2e has no S2F
scenario yet (it needs the GUI part of D-02/D-04).

## Research
Measured in `docs/perf/d-exunit.md` (5,000-test generated suite, real frames):
- before the spawn: debounce 150 ms (setting) + 0.6 ms median (scheduler, queue grant,
  formatter cache check, spawn);
- per event on the host: 1.4 µs (decode 0.85, model 0.27, catalog 0.25), no allocation for
  known tests;
- after the last result arrives: 1.7 ms median to the catalog.
Not yet measured: the GUI's render of the result, one or two frames (≤ 33 ms at 60 Hz).
A-03 has no comparator measurement for save-triggered test runs, so the value follows from
the measured floor plus headroom (tickets §3.2 lets the ratchet tighten it later).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `s2f.test.ide` p95 ≤ 200 ms on `library`** (150 debounce + ~3 core + ≤ 33 render + headroom) | Gates every IDE stage on the path, including the debounce | Same split naming as `ttw.*.ide` (ADR 0111) | Result appears ~0.2 s after the run ends at worst | Debounce changes need a budget change (intended) |
| B. Exclude the debounce (≤ 50 ms) | Tighter on the code | Hides a user-visible wait | — | A longer debounce would pass unnoticed |
| C. Wait for perf-e2e before any value | — | No gate in the meantime | — | Regressions in the core go unseen |

## Decision
Option A. The exact text to append to `perf/budgets.toml`:

```toml
# Save → result of the stale set (or the selected test) shown, IDE overhead above Mix
# (D-04, ADR 0256): the stale-run debounce (150 ms), queue grant, formatter cache check and
# spawn, then decode, model and catalog update of each result and the render of the last one;
# toolchain time (mix test, compile) excluded (ADR 0111). Measured by the ide-exunit gated test
# `phase_d::perf_ide_overhead_5000_tests` until a perf-e2e scenario records the GUI span.
[[budget]]
metric = "s2f.test.ide"
fixture = "library"
percentile = 95
unit = "ms"
threshold = 200.0
```

It parses and validates with the repository's budget schema (checked with
`cargo xtask perf ratchet --budgets <copy with this entry>`; a negative threshold is
rejected by the same check).

## Reasoning
1. **Performance.** The core's own part is ~3 ms; the budget is dominated by the deliberate
   debounce and leaves room for the GUI's render without letting a slow path (a blocking
   queue wait, a rescan on save) hide.
2. **Developer experience.** One number per fixture, in the same `.ide` split perf-e2e already
   reports for `ttw.*`; the ratchet tightens it once real GUI results exist.
3. **UI polish.** 200 ms from "tests finished" to "result shown" reads as immediate.

## Consequences
- The GUI part of D-04 adds the perf-e2e scenario (save in `fixtures/library`, stale on,
  phase `TestResultShown`), `split = true`, with the `mix test` span as toolchain time.
- Lowering `DEFAULT_DEBOUNCE` lowers the floor; the ratchet will propose tightening.

## How to overrule
Change `threshold`, or drop the debounce from the metric (option B) by starting the toolchain
span at the debounce's end.
