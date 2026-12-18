# 0235 — `hex.search` budget: IDE overhead above the network, p95 ≤ 2 ms on a recorded 30-package page (proposal)

**Status:** accepted (lead agent applied the budget, 2026-12-18, with a manifest entry for the recorded data directory)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-11/C-12, under spec §13.0 · **Tickets:** C-11 (budget: new `hex.search`, IDE overhead above network)

## Context
C-11 names a new budget, `hex.search`: the time the IDE adds to a package search beyond the
network. tickets.md §3.2 splits every metric into IDE overhead (gated) and external time
(tracked); here the external time is hex.pm's response (0.37–0.6 s measured, ADR 0230).

## Speed-of-light analysis
```text
Operation:          IDE part of one search answer: JSON parse into typed packages, rank,
                    cache store (network path) or cache load (revisit)
Data volume:        recorded "http client" page, 30 packages, 293,980 bytes (each package
                    lists all its releases: ~1,500 release records)
Minimal work:       one pass over the bytes; ~30 package and ~1,500 release records with
                    their strings; one file write of the body (network path)
Hardware bounds:    i7-11850H (Linux, the dev machine); DRAM ~20 GB/s; SIMD JSON
                    tokenizers ~2-3 GB/s; small-file write to page cache ~0.05-0.1 ms
Floor:              294 KB / 2.5 GB/s = 0.12 ms tokenize + ~0.05 ms write = ~0.17 ms
Target:             <= 5x floor; budget p95 <= 2 ms (hex.search)
Data layout:        serde_json straight into the final structs (no Value tree); unknown
                    fields skipped; raw body cached so revisits re-parse instead of
                    keeping a second representation (ADR 0231)
Known overheads:    serde_json is a scalar parser (~750 MB/s here); one String per release
                    field; JSON header + rename for the cache file
```

## Measurements
`cargo run --release -p ide-hex --example search_overhead` (300 runs each, the IDE part as
`Provenance.timing.ide`, network excluded):

| Path | p50 | p95 | max | ÷ floor (p95) |
|---|---|---|---|---|
| Network answer (parse, rank, disk + memory cache store) | 0.53 ms | 0.57 ms | 1.2 ms | 3.4× |
| Memory cache hit (parse) | 0.39 ms | 0.41 ms | 0.63 ms | — |
| Disk cache hit, new client (read + parse) | 0.55 ms | 0.58 ms | 0.76 ms | — |
| Same, 100-package page (773 KB, hex.pm's maximum), network answer | 1.41 ms | 1.47 ms | 2.0 ms | 3.4× |

For comparison: one live request was 0.6 s of network for 5.7 ms of IDE time in a **debug**
build (ide-hex unoptimized); budgets are release builds.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. p95 ≤ 2 ms on the recorded 30-package page (network path)** | ~3.5× headroom over today; catches a 4× regression | Deterministic: recorded input, no network | Results paint the frame after the response arrives |
| B. p95 ≤ 16 ms (one frame) | Hides 25× regressions | Same | Same |
| C. Budget end-to-end including network | Dominated by hex.pm and the link | Flaky; not IDE overhead | — |

## Proposal (exact text)
Append to `perf/budgets.toml`:

```toml
# Hex package search, IDE overhead above the network (C-11, ADR 0235): JSON parse, ranking
# and cache store for one 30-package search page recorded from hex.pm
# (crates/ide-hex/tests/data/hex/search-http-client.json); network time excluded. Measured
# by `cargo run --release -p ide-hex --example search_overhead` until a perf-e2e scenario
# records the GUI's `hex.search` span.
[[budget]]
metric = "hex.search"
fixture = "hex-search-http-client"
percentile = 95
unit = "ms"
threshold = 2.0
```

ide-hex is not proposed as a hot crate (`perf/hot-crates.toml`): search runs once per
debounced query, not per keystroke or frame.

## Consequences
- The GUI should record a `hex.search` span from `Provenance.timing.ide` (checklist in
  `crates/ide-hex/README.md`) so perf-e2e can gate the real path later.
- Raising `PER_PAGE` to 100 would still pass (1.47 ms) but with little headroom.

## How to overrule
Change the threshold or fixture in the TOML above before applying it.
