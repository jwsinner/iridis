# 0160 — Quick-open: own fzf-v2-style DP scorer over struct-of-arrays candidates, incremental narrowing with kept levels, packed-key top-k

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** B-04

## Context
B-04 needs file, module, function and test quick-open plus a command palette with aliases
(spec UX-01, C0). Budget `search.quickopen`: warm first results p95 ≤ 16 ms on the large
fixtures. `ide-search` is a hot crate (§3.4): steady-state keystrokes allocate nothing, no
std hash maps or locks. The A-04 demo slice (`FuzzyMatcher`, ADR 0034) is an fzf-v1-style
greedy matcher scoring an iterator of `&str` per keystroke. Five decisions: the matching
algorithm and scoring, whether to take a dependency, the candidate storage layout,
incremental narrowing, and ranking stability / top-k.

## Research
Measured on a 50k mixed set (20k paths, 30k symbol labels) and on 30.5k real candidates
(Elixir + Phoenix + LiveView + Ecto: paths and `ide_index` labels), single thread, top 200,
24 queries; tables in docs/perf/b-04-quickopen.md. Harness in a scratch crate (not
committed).

| Matcher | Licence | 50k mean / max ms | 30.5k mean / max ms | Ranking samples |
|---|---|---:|---:|---|
| A. Own DP (this ADR), narrowing | ours | 1.33 / 4.11 | 0.95 / 2.88 | `genserv` → `GenServer`; `kernel` → `Kernel`, `kernel.ex`; `router` → `*.Router` modules |
| A without narrowing | ours | 1.72 / 4.04 | 1.19 / 2.88 | same |
| B. fzf-v1 greedy (A-04 `FuzzyMatcher`) | ours | 2.9 / 3.6 | 1.8 / 2.6 | `genserv` → `gen_server.ex` paths first; greedy alignment mis-scores `sbad`-style acronyms when a letter occurs earlier |
| C. nucleo-matcher 0.3.1 | MPL-2.0 | 3.20 / 6.82 | 2.19 / 5.68 | good; no basename/exact-stem notion (`router` → `RouterHelper.*`) |
| D. frizbee 0.13 (SIMD Smith-Waterman) | MIT | 0.83 / 1.45 | 0.49 / 1.00 | worse for our candidates: `account`/`router`/`kernel` rank long paths (`conn_case_kernel.ex`) above the exact file; u16 scores; returns a fresh `Vec` per call (allocates per keystroke) |

- **fzf** (MIT, `src/algo/algo.go`) documents the v2 scheme this ADR adopts: score 16 per
  matched character, gap −3 then −1, boundary bonuses (whitespace 10, delimiter 9, other
  non-word 8, camelCase/digit 7), consecutive bonus 4 with the chunk's first bonus carried
  over, first-character bonus ×2. Our implementation is written from that description; no
  code was copied or translated. **No GPL source (in particular Zed's `fuzzy` crate) was
  read or followed.**
- **nucleo** is the same scheme, optimised (MPL-2.0, allowed file-level by deny.toml). Its
  strength is multi-threaded streaming over millions of items; at 50k single-threaded it was
  1.9–2.4× slower than A, and it cannot express our basename/exact-stem/symbol-segment
  bonuses without post-processing.
- **frizbee** is 1.6–2× faster on raw scoring (AVX2 across candidates), but its ranking on
  file paths is clearly worse without basename handling, it allocates per call, and its
  speed matters little: A is already 4× under the budget and narrowing removes most of the
  work after the first keystroke.
- Allocation: A allocates nothing after warm-up (tests/allocs.rs); B allocates nothing; C
  allocates per pattern parse; D allocates its result vector per call.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Own DP + SoA + narrowing** | 2nd fastest; p95 3.3 ms vs 16 ms budget; 0 allocs | ~1,400 lines incl. unit tests, no dependency; ranking rules local and tested | Best samples: exact file/module first, basename preferred, symbols by segment | We own the scorer's correctness (property-tested vs a naive matcher) |
| B. Keep fzf-v1 greedy | Similar speed, no narrowing | Exists | Greedy alignment mis-ranks; no exact-stem bonus | — |
| C. nucleo-matcher | 1.9–2.4× slower here | One dependency (MPL-2.0 file-level obligations if modified) | Good, minus basename/stem | MPL notice handling |
| D. frizbee | Fastest raw scoring | One dependency | Worst path ranking of the four | Allocation per call breaks §3.4 |

## Decision
Option A.

- **Scorer** (`src/quick/score.rs`): ASCII-case-insensitive, `\` = `/`, spaces in the
  query ignored. Character-bag prefilter (u64) → greedy forward pass (first possible
  position of each query byte; rejects non-matches) → last occurrence of the last byte and a
  backward greedy pass bound each DP row to `[first[i], late[i]]` → fzf-v2 optimal
  alignment with two rolling rows. One-byte queries skip the DP. Windows over 32,768 cells
  fall back to the greedy alignment. Multi-byte UTF-8 query characters must match
  contiguously. Extras over fzf: +2 per matched byte in the basename (baked into the bonus
  array), +24 when the whole query lies in the basename (tried first), +4,096 when the query
  equals the basename or its stem (`account` = `account.ex`, `deposit` =
  `Mod.deposit/2`), string start counts as a whitespace boundary (`GenServer` beats a test
  named "translates GenServer crashes").
- **Candidates** (`Candidates`): one append-only struct of arrays per source — original
  text, lowered text, per-byte bonus, start offsets, basename/stem offsets, bag, bias.
  `CandidateKind::{Path, Symbol, Plain}` decides basename and stem (symbol labels exactly as
  `SymbolTable::label_into` writes them: modules, `Mod.fun/2`, `Mod.fun/1..3`, tests
  `ModTest "name"`). `push_with` fills from `label_into` through a reused buffer.
- **Narrowing** (`QuickOpen`): a stack of levels, one per typed prefix (≤ 32), each the
  packed keys of its matches in candidate order. Typing scores only the longest kept
  prefix's matches; backspace (or the same query) reuses a level without scoring. A
  candidate-set revision change resets the levels.
- **Ranking and top-k**: key = score (24 bits) | inverted length (16) | inverted index
  (24), so the order is total and deterministic: score desc, shorter first, earlier first;
  `select_nth_unstable` then a sort of k. Results are identical to scoring from scratch
  (property test), so ranking is stable across keystrokes. Optional per-candidate bias
  (open/recent files) is added to the score.
- **Palette** (`CommandPalette`): title and aliases are candidates of one set; a command's
  score is its best candidate's, alias matches −1 so titles win ties; reported alias index
  for a hint ("Open IEx — repl").

## Reasoning
1. Performance: 3.3 ms p95 on 50k under load, 0 allocations per keystroke, worst keystroke
   9.5× the scalar floor (docs/perf/b-04-quickopen.md); narrowing makes typing 4–20×
   cheaper than the first key and backspace ~100× cheaper. SIMD (D's lever) is left as a
   later optimisation behind the same API if a fixture ever needs it.
2. Developer experience: no new dependency; one small module with property tests; ranking
   rules are named constants with tests for each expectation.
3. UI polish: the ranking samples above; deterministic order (no jumping rows); match
   positions for highlighting from a traceback of the same DP.

Tradeoff accepted: fzf's constants favour consecutive runs that start at a boundary, so an
acronym query can lose to a word containing the letters contiguously with a capital in the
middle (e.g. `sbad` ranks `Sandbox.Adapter.call/2` above `SampleBank.Account.deposit/2`).
That is fzf's behaviour too; tuning it is a UI-polish follow-up with real usage data.

## Consequences
- `FuzzyMatcher` stays for the A-04 GUI pickers; the GUI should move to `Candidates` +
  `QuickOpen` (crate README lists the changes). B-04's GUI half does that.
- Memory: ~3 bytes per candidate byte + 26 bytes per candidate (50k ≈ 6.6 MB); levels hold
  8 bytes per match per kept prefix.
- Reversal: the scorer is internal to `ide-search`; swapping in nucleo or frizbee is a
  change to `score.rs` and `open.rs` only.

## How to overrule
Pick C or D: replace `score::score/positions` with the library call and drop the bonus
array; narrowing, top-k and the palette keep working. Expect the ranking tests in
tests/quickopen.rs to need new expectations.
