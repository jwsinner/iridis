# 0262 — `index.open_cached` budget: warm-cache cold index of phoenix-with-deps, p95 ≤ 10 ms (proposal)

**Status:** accepted (lead agent applied the budget and manifest entry, 2026-12-18; enforcement needs the p95 line in `depcache_report`)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-01, under spec §13.0 · **Tickets:** P-01

## Context
`index.cold` (≤ 3× floor, phoenix-with-deps) gates a scan of every file. With the
dependency cache (ADR 0260), the usual open is the warm one: dependency rows come from the
cache and only project files are scanned. Nothing gates that path yet. A regression in
cache lookup, for example re-reading files on a hit, would pass `index.cold` unnoticed.

## Speed-of-light analysis
```text
Operation:          index_workspace_cached with every dependency entry present: walk the
                    project, read mix.lock, validate 156 entries (153 by lock entry and
                    the .hex marker, 3 by lstat fingerprint), scan 1,110 project files,
                    merge cached and scanned rows into one table
Data volume:        project sources 7.3 MB (1,110 files); cache entries 948 KB;
                    37,289 rows in the result
Minimal work:       the project-file scan (the index.cold path restricted to 1,110 of
                    2,868 files) plus one read + xxh3 of 948 KB plus the merge
Hardware bounds:    i7-11850H, 16 threads; xxh3 ~30 GB/s; one small-file read ~3 µs
Floor:              the measured fresh scan scaled by bytes: 12.8 ms x 7.3 / 20.2 MB
                    = ~4.6 ms for the project files (index.cold is itself within 3x of
                    its floor, so this is an estimate on top of a measured path);
                    cache load 0.46 ms serial / ~0.1 ms on 16 threads
                    => ~4.7 ms
Target:             budget p95 <= 10 ms (~2x this floor)
```

Measured warm: 5.96 ms median (5.70–6.39) at load average 3–12, and 7.62 ms (6.47–9.07) at
load average 6.8 (ADR 0260). This is close to the floor because almost all the remaining
time is the project scan, which `index.cold` already gates.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. `ms`, p95 ≤ 10 ms on phoenix-with-deps** | ~1.6× headroom over the quiet-machine median; catches a lookup that falls back to scanning (≥ 12.8 ms) | Same fixture and driver as `index.cold`; one number | Symbols ready within the first frames after open |
| B. `x-floor` ≤ 2.0 relative to a project-only floor | Tracks hardware changes | Needs a second floor measurement in the driver | Same |
| C. Ratio to the fresh scan ≤ 0.6 | Machine-independent | Two measurements per run; noisier | Same |
| D. No budget; rely on the instruction-count bench (`open_cached`, 2.29 M Ir vs 8.73 M fresh) | Catches instruction growth, not I/O | Already exists | — |

A, with D kept as the deterministic regression check.

## Proposal (exact text)
Append to `perf/budgets.toml` after the `index.cold` entry:

```toml
# Cold structural index with a warm dependency cache (P-01, ADR 0260/0262): dependency
# rows from the on-disk cache (lock entry or stat fingerprint), project files scanned.
# Measured by `cargo run --release -p ide-index --example depcache_report` ("cached,
# warm") until the perf driver records it.
[[budget]]
metric = "index.open_cached"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 10.0
```

The metric name and fields follow the schema in `xtask/src/perf/budgets.rs` (dotted
lowercase words, `_` allowed). No new fixture is needed.

## Consequences
- The `depcache_report` example reports p50 and spread today. The reference-machine driver
  needs a p95 line for this metric before the budget is enforced.
- ide-index stays a hot crate. No `perf/hot-crates.toml` change is proposed, and
  `ide-mixlock` is not proposed as hot (ADR 0261).

## How to overrule
Change `threshold` or `unit` in the TOML above before applying it, or drop it and keep
option D.
