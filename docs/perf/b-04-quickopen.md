# B-04 — Quick-open: speed-of-light analysis and measurements

Ticket B-04 · Budget: `search.quickopen` (warm first results p95 ≤ 16 ms, fixture
`phoenix-with-deps`) · Crate: `ide-search` (hot, tickets §3.4) · Decision: ADR 0160

**Machine (Tier 0, informational per tickets §3.5):** Intel i7-11850H, 8 cores / 16 threads,
L1d 48 KiB/core, L2 1.25 MiB/core, L3 24 MiB, 32 GiB RAM; Ubuntu, Linux 6.8; rustc 1.100.1,
release / bench profile. Shared with other agents' builds (load average 3–10 during the
runs): wall-clock numbers carry roughly ±20% noise; instruction counts are exact.

Reproduce:

```text
cargo xtask bench instr --package ide-search          # benches/instr_quickopen.rs
cargo test -p ide-search --test allocs                 # zero allocations per keystroke
cargo run --release -p ide-search --example search_report -- quickopen DIR...   # wall p50/p95
```

## Candidate set

The budget fixture `phoenix-with-deps` has not been committed yet (A-03). Two stand-ins:

- **Synthetic 50k** (`tests/common/synth.rs`, generated at test and bench time, nothing
  under `fixtures/`): 20,000 paths (60% `lib/`/`test/`, 40% `deps/<dep>/…`) and 30,000
  symbol labels (15% modules, 75% `Module.function/arity`, 10% test labels), 1,774,651 bytes,
  35.5 B per candidate. Used by the instruction-count benchmarks and the allocation test.
- **Corpus 50k**: Elixir 1.20.5 + Phoenix 1.8.19 + LiveView 1.2.18 + Ecto 3.4.5 (the
  sources a Phoenix project with deps carries): 1,826 paths and 28,644 symbol labels from
  `ide_index::index_workspace` + `SymbolTable::label_into`, padded with 19,530 synthetic
  candidates to 50,000 (42 B average for the real part).

## Speed-of-light analysis

```text
Operation:          One keystroke in quick-open: score the query against every candidate
                    that can still match, return the best 200 in rank order.
Data volume:        50,000 candidates, 1.77 MB of text (synthetic) — first keystroke scans
                    all of it; later keystrokes only the previous level's matches.
Minimal work:       Decide "is the query a subsequence" for each candidate: one pass over
                    its bytes (an AND with a 64-bit character bag first rejects candidates
                    missing a query letter without touching the text). Score the matches
                    (any scoring that looks at alignment must read the matched window).
                    Select the top k: O(n) selection, sort k. No allocation, no syscall.
Hardware bounds:    1.77 MB fits in L3 (24 MiB); L3 streaming ~50 GB/s, DRAM ~20 GB/s.
                    Scalar byte loop ~1 byte/cycle at ~4.5 GHz; AVX2 32 bytes/cycle.
Floor:              Memory: 1.77 MB / 20 GB/s ≈ 0.09 ms. Compute, scalar, one compare and
                    branch per byte (≈ 2 instructions/byte): 3.5 M instructions ≈ 0.4 ms.
                    Typing after the first key only rescans the surviving set (5–50% of it).
Target:             ≤ 10× the scalar floor in instructions on the first keystroke, and
                    `search.quickopen` p95 ≤ 16 ms with margin for slower machines (≥ 4×).
Data layout:        `Candidates` is a struct of arrays: `lower` (ASCII-lowercased bytes, `\`
                    → `/`) and `bonus` (one precomputed boundary bonus per byte) are the only
                    arrays the inner loop reads; `bags` (u64 per candidate), `starts` (u32),
                    `base`/`stem` (u32) and `bias` (i16) are read once per candidate. Each
                    narrowing level stores the matches' packed u64 ranking keys (index
                    embedded), in candidate order, in one arena.
Known overheads:    The DP scorer (optimal alignment, ADR 0160) costs ~10–15 instructions per
                    cell over the match window instead of the one compare per byte of a
                    plain subsequence test; accepted for ranking quality (the greedy
                    alternative mis-ranks, see ADR 0160). Basename-then-path: for path
                    candidates the basename is tried first, so non-matching paths are
                    scanned 1–2×.
```

## Instruction counts (Callgrind, synthetic 50k, `benches/instr_quickopen.rs`)

| Benchmark | Ir | per candidate scanned | ÷ scalar floor |
|---|---:|---:|---:|
| first key `a` (50,000 scanned, 47,844 match) | 24,762,302 | 495 | 7.1× |
| first key `s` | 20,404,775 | 408 | 5.8× |
| paste `account` (50,000 scanned) | 11,738,666 | 235 | 3.4× |
| second key `ac` (scans the 47,844 `a` matches) | 31,842,411 | 666 | 9.5× |
| narrow `acco` → `accou` | 7,066,509 | — | — |
| narrow `ecto` → `ectoq` | 1,456,560 | — | — |
| backspace `acco` → `acc` (level reused, no scoring) | 317,077 | — | — |
| highlight positions for 20 visible rows | 49,926 | 2,496 per row | — |
| palette keystroke `repl`, 401 commands / 1,203 texts | 19,511 | 16 | — |

The worst keystroke (second key on a one-letter level: nearly every candidate matches and
is scored by the DP) is 9.5× the scalar floor, inside the §3.3 review threshold. Narrowing
makes later keystrokes 4–20× cheaper than the first; backspace is a copy and a selection.

## Wall clock (corpus 50k, `examples/search_report.rs quickopen`, 12 typing sessions × 29
rounds, each keystroke timed)

| | p50 | p95 | max |
|---|---:|---:|---:|
| first keystroke | 2.01 ms | 2.37 ms | 2.82 ms |
| typing (narrowing) | 1.20 ms | 3.56 ms | 5.08 ms |
| backspace | 0.011 ms | 0.059 ms | 0.078 ms |
| **all keystrokes** | **0.17 ms** | **3.27 ms** | 5.08 ms |

**`search.quickopen`: p95 3.3 ms against the 16 ms budget (4.9× margin)**, under load; the
first results of a fresh picker are the "first keystroke" row (p95 2.4 ms). Building the
50k `Candidates` set takes 9–13 ms once (when the file list or symbol table changes, not
per keystroke). Achieved ÷ floor for wall time: first keystroke 2.0 ms ÷ 0.4 ms scalar floor
≈ 5×, ÷ 0.09 ms memory floor ≈ 22× (the matcher is compute-bound, as designed).

## Matcher comparison (ADR 0160)

Median ms per query over 24 queries (single thread, top 200, same machine and load), from
`/tmp`-only harness code (not committed; numbers recorded here):

| Matcher | synthetic 50k mean / max | corpus 30.5k mean / max |
|---|---:|---:|
| ide-search DP, fresh each query | 1.72 / 4.04 | 1.19 / 2.88 |
| ide-search DP, incremental narrowing | 1.33 / 4.11 | 0.95 / 2.88 |
| fzf-v1 greedy (the A-04 `FuzzyMatcher`) | 2.9 / 3.6 | 1.8 / 2.6 |
| nucleo-matcher 0.3.1 (MPL-2.0) | 3.20 / 6.82 | 2.19 / 5.68 |
| frizbee 0.13 (MIT, SIMD Smith-Waterman) | 0.83 / 1.45 | 0.49 / 1.00 |

## Allocations

`tests/allocs.rs`: after one warm-up pass over the same typing, every keystroke
(`QuickOpen::update`), backspace, empty query, and `positions` for the 20 visible rows
allocates **0** times on the 50k set; palette keystrokes allocate 0 times.
