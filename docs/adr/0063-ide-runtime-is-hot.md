# 0063 — ide-runtime is a hot crate

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11a, under spec §13.0 (lead agent reviews) · **Tickets:** A-11a, A-12

## Context
tickets.md §3.4 lists the initial hot crates (ide-doc, ide-index, ide-search, ide-proc, ide-ui
render paths; ide-perf was added by ADR 0041). A-11a asks whether ide-runtime, which now
holds the framed channel, should be one. Hot crates get the clippy rules of
`perf/hot-clippy.toml` (no `HashMap`/`HashSet`, `Mutex`/`RwLock`, `format!` without a
`HOT-OK` justification, ADR 0006) and are expected to keep steady-state paths allocation-free.

## Research
- Per-message paths in ide-runtime: frame decode and dispatch for every ExUnit event (on the
  `s2f.test` path, bursts of 10k/s and more), and from A-12 the decoding of up to 1 MiB
  bounded term snapshots (`s2f.app`, RT-02) and node-list reconciliation (RT-04).
- Writing the channel under the rules needed one exception: the pending-request table is a
  `Mutex<Vec<_>>`, touched once per request and once per response, never per byte
  (`// HOT-OK` in `host.rs`). `Display` impls use `write!`, not `format!`. Tests and benches
  carry file-level `HOT-OK` allowances, as in ide-proc and ide-index.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Hot** | Lints catch string-keyed maps, locks and formatting before they reach the per-event and snapshot-decoding paths | A few `HOT-OK` annotations; `check-hot` keeps the clippy.toml in sync | — | — |
| Not hot; rely on allocation tests and review | Regressions in A-12's decoder found later, if at all | No annotations | — | Drift between crates on the same data path |

## Decision
ide-runtime is hot: added to `perf/hot-crates.toml`, with `crates/ide-runtime/clippy.toml`
copied from `perf/hot-clippy.toml` (verified by `cargo xtask check-hot`).

## Reasoning
Performance is the first priority and the crate carries per-event and large-payload decoding
paths; the cost to developer experience was one justified exception. UI polish is unaffected.

## Consequences
A-12's ETF/JSON decoding and node-list code are written under the hot rules (interned atoms,
no string-keyed maps, reused buffers).

## How to overrule
Remove `ide-runtime` from `perf/hot-crates.toml` and delete `crates/ide-runtime/clippy.toml`;
the `HOT-OK` allowances become no-ops.
