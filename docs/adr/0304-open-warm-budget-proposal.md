# 0304 — `open.warm` budget: saved-tree open of phoenix-with-deps, p95 ≤ 1.0 ms (proposal)

**Status:** proposed (needs the lead to apply it to `perf/budgets.toml` and
`fixtures/manifest.toml`)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-03, under spec §13.0 · **Tickets:** P-03

## Context
`fs.walk` (≤ 3× floor, phoenix-with-deps) gates the cold walk. P-03 makes the usual open a
warm one (ADR 0301): the saved tree is read, its ignore files re-read, every walked
directory `stat`ed, and only changed directories re-listed. Nothing gates that path. A
regression that, for example, re-lists every directory or falls back to a walk on every
open would pass `fs.walk` unnoticed.

## Speed-of-light analysis
```text
Operation:          TreeCache::open of phoenix-with-deps with nothing changed: discover
                    the repository rules, read and check the 63 KiB snapshot, rebuild the
                    tree (1,689 entries) through the walk's install path, re-read 1 ignore
                    file, stat the root and 200 walked directories
Data volume:        63 KiB file; 201 stats; 1,689 entries
Minimal work:       one read + xxh3 of 63 KiB (~5 µs), the decode and install (~40 µs
                    per 1,000 entries, measured at 10k: 0.44 ms), 201 statx (~0.5 µs
                    each in the page cache, ~100 µs serial)
Hardware bounds:    i7-11850H, 16 threads; statx ~0.5–1 µs cached
Floor:              ~0.07 ms load + ~0.10 ms stats ≈ 0.17 ms
Measured:           0.25–0.31 ms median (load 0.07 ms, re-stat 0.15–0.17 ms), against
                    a 1.39–1.63 ms cold walk
Target:             budget p95 <= 1.0 ms (~3–4x the median, ~6x the floor; still below
                    the cold walk, so a silent fallback to walking fails it)
```

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. `ms`, p95 ≤ 1.0 ms on phoenix-with-deps** | Fails on a fallback to walking (≥ 1.4 ms) and on per-directory re-listing; enough headroom for load noise | Same fixture as `fs.walk`; one number from one example | Tree in the first frame on reopen |
| B. `x-floor` ≤ 3 with a re-stat floor | Tracks hardware | The perf driver needs a second floor (stat only) | Same |
| C. Ratio to the cold walk ≤ 0.35 | Machine-independent (measured 0.18–0.21) | Two measurements per run; noisier at sub-ms | Same |
| D. On the 100k-entry generated tree (10.6 ms warm) | Exercises the parallel re-stat | Not a manifest fixture | — |

A. The generated 100k tree stays in the perf report as a scaling check.

## Proposal (exact text)
Append to `perf/budgets.toml` after the `fs.walk` entry:

```toml
# Warm open of the project tree (P-03, ADR 0301/0304): the saved tree read, checked and
# validated by re-stat of every walked directory, nothing re-listed. Measured by
# `cargo run --release -p ide-fs --example warm_open` ("warm open ms" on
# phoenix-with-deps; the example prints medians, the perf driver should record p95).
[[budget]]
metric = "open.warm"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 1.0
```

and add `"open.warm"` to the `metrics` list of `phoenix-with-deps` in
`fixtures/manifest.toml`, next to `"fs.walk"`.
