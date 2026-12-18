# 0021 — License allowlist: add 0BSD, CC0-1.0 and BSL-1.0

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-01, A-04

## Context
tickets.md §2 allows MIT, Apache-2.0, BSD-2/3, ISC, Zlib, Unicode-3.0, MPL-2.0 and OFL-1.1
(fonts), and says anything else needs a decision. The GPUI dependency graph adds:
`0BSD` (`enum-iterator`), `CC0-1.0` (`notify`, `tiny-keccak`) and `BSL-1.0` (`xxhash-rust`).

## Research
- **0BSD:** permissive, no attribution requirement (OSI-approved).
- **CC0-1.0:** public-domain dedication with a permissive fallback. It explicitly withholds a
  patent license, which matters for code that might be patented; the crates here are small
  utilities (a file watcher and a hash function).
- **BSL-1.0** (Boost): permissive; requires the notice only in source distributions, not binaries.
- None is copyleft; none restricts selling, relicensing or source-available distribution, so
  all §2 options (permissive, copyleft, source-available, paid) stay open.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Add all three to the allowlist | — | New crates under these licenses pass without a new decision | — | CC0's missing patent grant applies to every future CC0 crate |
| B. Per-crate exceptions only | — | Each new crate under these licenses needs a record | — | Tighter scrutiny |
| C. Replace the crates | — | Forks of GPUI internals | — | Not feasible for transitive deps |

## Decision
Option A.

## Reasoning
None of them threatens any licensing direction in §2, and per-crate exceptions would create
recurring decisions with no real risk behind them. The patent caveat on CC0 is noted here so a
future review of the dependency graph (F-02) can check large CC0 dependencies specifically.

## How to overrule
Move the three entries from `allow` to `[[licenses.exceptions]]` for the named crates.
