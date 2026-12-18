# Phase D GUI (tests navigator, gutter, RUN dock, failure panel, stale on save): performance

Measured 2026-12-18 on the shared Linux machine (software rendering under Xvfb, run image
`iridis-linux-run:spike`), release builds unless noted. **base** is `ticket/d-gui`'s base
32f35b9 (Phase D core merged, no GUI); **new** is `ticket/d-gui`. Elixir 1.20.5 / OTP 29.2.
Decisions: ADRs 0270–0275.

## Startup (`cargo xtask perf-e2e --exe … --runs 5`, interleaved rounds)

| Metric (p50, ms) | base r1 | base r2 | base r3 | new r1 | new r2 |
|---|---:|---:|---:|---:|---:|
| `launch.cold` (budget 500) | 88.8 | 89.1 | 89.4 | 89.7 | 86.4 |
| `ttw.s1.cold` | 112.0 | 109.2 | 111.4 | 106.2 | 105.9 |
| `ttw.s2.cold` (now includes the test tree) | 99.9 | 101.7 | 101.9 | 99.0 | 97.7 |
| `ttw.s4.cold` | 658 | 668 | 663 | 665 | 663 |
| `compile.redundant` (budget 0) | 0 | 0 | 0 | 0 | 0 |

The first version waited for the services' model before discovering tests and moved
`ttw.s2.cold` to ~110 ms; discovery now starts in `main()` with the other prefetches and is
taken synchronously on open (ADR 0270), so `ttw.s2` is unchanged although it now waits for the
test tree too.

`phoenix-with-deps` (hexpm, 315 test files, 5,610 tests; restricted mode, 17 interleaved runs
each): tests discovered in 19–22 ms (warm page cache); `ttw.s2` p50 917.6 → 919.5 ms, p95
948.4 → 946.4 ms (the outline of the deps dominates); `ttw.s1` p50 91.3 → 92.8 ms, p95 97.4 →
106.2 ms (the discovery thread runs beside startup; within this machine's noise, to watch).

## Editor (`IRIDIS_PERF_EDIT`, ADR 0153)

| Binary | 10k `edit.input` work p95 | 10k handled p95 | 50k work p95 | 50k handled p95 | 10k / 50k open p95 |
|---|---:|---:|---:|---:|---:|
| base | 6.35 | 1.96 | 10.64 | 5.40 | 25.2 / 28.1 |
| new | 5.15 | 1.31 | 11.09 | 5.93 | 27.4 / 31.1 |

Within a frame; differences are noise. Quick open: no ide-search or picker code changed.

## Streaming a large run (`IRIDIS_PERF_S2F=run-all`, ADR 0270)

Generated project: the library fixture plus 50 files × 100 tests (5 describes each, one
failing map assertion per file) = 5,018 tests. Run All, the TESTS view shown, 6 runs:

| | p50 | p95 | max |
|---|---:|---:|---:|
| event folded → frame drawn (per UI wake, n ≈ 1,600–2,350 per run) | 3.0–4.5 ms | 7.8–11.4 ms | 33 ms |
| navigator recompute (n ≈ 20–27 per run) | 0.09–0.12 ms | 0.42–1.37 ms | 2.1 ms |
| `mix test` exit → last result drawn | 4–14 ms | | |

`mix test` itself took 1.04–1.11 s (4,972 passed, 50 failed, 1 skipped). The spec's
"ExUnit event → rendered result p95 ≤ 250 ms on a 1,000-test run" (D-02) holds at 5× the size
with ~20× margin. The UI thread receives one wake per driver burst (≤ 1,024 events), never
one per event.

## `s2f.test` (perf-e2e scenario `s2f-library`, ADR 0275; 10 runs + 1 warm-up)

| Metric | p50 | p95 | Budget |
|---|---:|---:|---|
| `s2f.test` | 709.2 | 940.0 | – |
| `s2f.test.ide` | 161.5 | 179.4 | p95 ≤ 200: ok |
| `s2f.test.toolchain` | 548.9 | – | – |

The IDE part is the 150 ms debounce plus ~10–30 ms (scheduler, queue grant, formatter cache
check, spawn) plus 3–15 ms from `mix test`'s exit to the drawn result. Before the driver
waited for Expert to settle the save raced Expert's first build: `.ide` p50 178.6 / p95 201.2.
Before the inactive-window frame cap was lifted for the driver, exit → shown had p95 44 ms
(30 fps).

## Other

- Release binary 318.0 MB vs 308.2 MB (unstripped, debuginfo); 9 extra icons are a few KiB,
  the rest is the new GUI code.
- Run dock idle: no timer. While a Mix job runs, a 100 ms ticker reads its output; test runs
  wake the UI through their driver.

## Reproduce

```sh
# Startup and s2f (perf/e2e.toml with ADR 0275's scenario appended):
cargo xtask perf-e2e --exe target/release/iridis --scenario ttw-library-cold --runs 5
cargo xtask perf-e2e --exe target/release/iridis --scenario s2f-library --runs 10
# Streaming: a project with many tests, then
IRIDIS_TRUST_FOR_PERF=1 IRIDIS_PERF_S2F=run-all IRIDIS_TRACE=/tmp/t.json \
  IRIDIS_TRACE_EXIT_AFTER=save.test_result_shown target/release/iridis <project> <file>
grep "tests ui:" <data dir>/logs/iridis.log
```
