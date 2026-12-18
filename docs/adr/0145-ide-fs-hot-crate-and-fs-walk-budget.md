# 0145 — ide-fs is a hot crate; `fs.walk` budget ≤ 3× floor

**Status:** accepted (lead agent applied both protected files, 2026-12-18)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent decides) · **Tickets:** B-03, B-06

## Context
tickets §3.1: rigor is mandatory for code on a path in `perf/budgets.toml`; B-03 creates
`fs.walk` "set from speed-of-light analysis". The walk is on `ttw.s1` (the tree must be
visible with the restored editor), refresh runs on every watcher batch, and the watcher
must stay bounded under storms. Hot-crate rules (§3.4) are enforced by
`perf/hot-crates.toml` + a copy of `perf/hot-clippy.toml` (ADR 0006).

## Research
- The crate already complies: `crates/ide-fs/clippy.toml` is a verbatim copy of
  `perf/hot-clippy.toml`, and `cargo clippy -p ide-fs --all-targets -D warnings` passes
  (no `HashMap`/`HashSet`, `Mutex`/`RwLock` or `format!` in library code; tests and
  benchmarks carry the usual `HOT-OK` allow). `BTreeMap` is used for the debounce state (bounded, path keys).
- Measured achieved ÷ floor: median 1.62× (10k Phoenix), 1.48× (100k umbrella)
  (docs/perf/b-03-walk.md).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Hot crate; `fs.walk` = ≤ 3.0× floor on `phoenix-with-deps` (until A-03's fixture exists: the generated `phoenix-660`/`umbrella-10x660`)** | Rules and gate keep the walk near the floor | `HOT-OK` comments for exceptions | — | — |
| B. Not hot, absolute budget in ms | Absolute numbers differ by OS and disk | No lint friction | — | Drifts from the floor unnoticed |

## Decision
Option A. Applied by the lead agent:

```toml
# perf/hot-crates.toml
crates = ["ide-doc", "ide-index", "ide-search", "ide-proc", "ide-perf", "ide-runtime", "ide-fs"]

# perf/budgets.toml
[[budget]]
metric = "fs.walk"
fixture = "phoenix-with-deps"
unit = "x-floor"
threshold = 3.0
```

## Reasoning
1. **Performance.** The walk and refresh run on every project open and every file change.
2. **Developer experience.** The crate already passes the hot lints; nothing to change.
3. **UI polish.** —

## Consequences
`cargo xtask check-hot` then also checks `crates/ide-fs/clippy.toml`. `perf-e2e` needs a
scenario that reports `fs.walk` as achieved ÷ floor (`examples/walk_ratio.rs` computes it).

## How to overrule
Leave both protected files unchanged; delete `crates/ide-fs/clippy.toml` if the lints are
unwanted.
