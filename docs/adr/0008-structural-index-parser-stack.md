# 0008 — Structural index parser stack: tree-sitter 0.27 with crates.io grammars

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-10

## Context
ST-01 (spec §4, §8.3) names tree-sitter-elixir and tree-sitter-heex in the host. A-10 has to
pick concrete crates and versions that build on all three OSes, are MIT/Apache licensed
(tickets §2), and support incremental reparse within `index.reparse` (p95 ≤ 2 ms, 3k lines).

## Research
- crates.io (checked 2026-12-18): `tree-sitter` 0.27.3 (MIT), `tree-sitter-elixir` 0.3.5
  (Apache-2.0), `tree-sitter-heex` 0.8.1 (MIT), `tree-sitter-highlight` 0.27.3 (MIT),
  `tree-sitter-language` 0.1.9 (MIT). Both grammar crates depend only on
  `tree-sitter-language ^0.1` (their `tree-sitter` dependency is dev-only), so they work with
  any core version that accepts their ABI; tree-sitter 0.27 loads both.
- Both grammars ship `highlights.scm`; tree-sitter-elixir also ships `injections.scm` that
  maps `~H` to HEEx.
- The core and grammars are C compiled by `cc`; on Linux this builds with the system compiler.
  Cross-checking `x86_64-pc-windows-msvc` from Linux fails in `cc` (no `lib.exe`); the hosted
  Windows CI job builds it natively.
- Parse-conformance: Elixir 1.20.5 stdlib (567 files, 8.7 MB) and Phoenix 1.8.19 +
  LiveView 1.2.18 + Ecto 3.4.5 (535 files, 5.7 MB) parse with **zero** error nodes.
- `memchr` 2 (MIT or Unlicense) was already in the tree via `regex`; used for the body-skip
  byte scan.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. tree-sitter 0.27 + crates.io grammars | 0.1 ms incremental reparse at 3k lines; ~8 MB/s cold parse per core | Plain Cargo deps, no vendoring; grammar updates are version bumps | Bundled highlight queries ready | C code needs a C compiler per OS (normal for Rust GUIs) |
| B. Vendor grammar sources from GitHub at a pinned commit | Same | Manual updates, protected-path churn | Same | Drift from published crates |
| C. Hand-written Rust Elixir parser now | Potentially faster cold scan | Months of work, no corpus parity | No highlight queries | Spec §8.3 defers this until the corpus shows a need |

## Decision
Option A: `tree-sitter = "0.27"`, `tree-sitter-elixir = "0.3.5"`, `tree-sitter-heex = "0.8.1"`,
`memchr = "2"`; `tree-sitter-highlight` only as a dev-dependency for comparison benchmarks.

## Reasoning
Performance: incremental reparse is 0.11 ms p95 on a 3k-line file, far inside the budget; the
cold-scan cost (≈ 240× the warm-cache floor) is a tree-sitter property that A-10b addresses
with a purpose-built scanner behind the same extraction types, not by switching parsers for
open documents. Developer experience: standard crates, licences on the allowlist,
`cargo deny check licenses` passes.

## Consequences
A-10b is unblocked (cold indexing is above 5× floor; see docs/perf/a-10-index.md). Windows
builds need MSVC (`cl.exe`) or clang-cl, as for any C dependency.

## How to overrule
Pin different versions in `crates/ide-index/Cargo.toml`; rerun the golden, incremental and
corpus tests. Replacing tree-sitter entirely would rewrite `extract.rs`, `parsed.rs` and
`highlight.rs` but not the public data types.
