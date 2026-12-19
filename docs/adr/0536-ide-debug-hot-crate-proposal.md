# 0536 — ide-debug is a hot crate (proposal for `perf/hot-crates.toml`)

**Status:** accepted; the lead applied the `perf/hot-crates.toml` line at the DBG-03 merge (2026-12-19).
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-03, under spec §13.0 · **Tickets:** DBG-03 · **Related:** ADRs 0006, 0063, 0225

## Context
tickets.md §3.4 lists `ide-debug` as a hot crate. Its snapshot is read on every UI frame
while debugging, and a stop's decode lies on the `debug.break` budget path. The rules:
no `HashMap`/`HashSet`, no `Mutex`/`RwLock`, and no `format!` in library code. They are
enforced by `perf/hot-crates.toml` and a verbatim copy of `perf/hot-clippy.toml`
(`cargo xtask check-hot`).

## Research
- `crates/ide-debug/clippy.toml` is a verbatim copy of `perf/hot-clippy.toml`.
  `cargo clippy -p ide-debug --all-targets -- -D warnings` passes. Library code has no
  exceptions: sorted `Vec`s, `ArcSwap` and channels; text built with `write_fmt`.
  Tests carry the usual `HOT-OK` allow.
- `cargo xtask check-hot` passes with the line below applied locally (not committed).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Hot crate** | Lints keep locks and hash maps off the frame and stop paths | Already passes | — | — |
| B. Not hot | — | — | — | Regressions unnoticed by `check-hot` |

## Proposal (exact text)

```toml
# perf/hot-crates.toml
# Crates subject to the hot-path code rules in tickets.md §3.4.
# Each listed crate must contain a clippy.toml identical to perf/hot-clippy.toml
# (checked by `cargo xtask check-hot`). Protected path: lead-agent decision only.
crates = ["ide-doc", "ide-index", "ide-search", "ide-proc", "ide-perf", "ide-runtime", "ide-fs", "ide-git", "ide-term", "ide-debug"]
```

No `perf/budgets.toml` change: `debug.break` and `debug.step` exist (ADR 0494).

## How to overrule
Leave `perf/hot-crates.toml` unchanged; `crates/ide-debug/clippy.toml` is harmless.
