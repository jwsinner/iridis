# 0225 — ide-git is a hot crate (proposal for `perf/hot-crates.toml`)

**Status:** proposed (protected path `perf/hot-crates.toml`; the lead applies it or rejects it)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-09 (core), under spec §13.0 · **Tickets:** C-09 · **Related:** ADRs 0006, 0145, 0221

## Context
Hot-crate rules (tickets §3.4) apply to crates on keystroke and frame paths. The rules:
no `HashMap`/`HashSet`, no `Mutex`/`RwLock`, no `format!` in library code, and zero
allocations on the hot path. They are enforced by `perf/hot-crates.toml` and a verbatim
copy of `perf/hot-clippy.toml` in the crate (`cargo xtask check-hot`). ide-git's
`LineMarkers::update` runs on every keystroke in a file under version control, and
`LineMarkers::markers` runs on every gutter paint (ADR 0221).

## Research
- `crates/ide-git/clippy.toml` is a verbatim copy of `perf/hot-clippy.toml`.
  `cargo clippy -p ide-git --all-targets -- -D warnings` passes with it. Library code
  has no exceptions; tests, examples and benches carry the usual `HOT-OK` allow.
- `tests/allocs.rs` asserts zero allocations for `update` and `markers()` after warm-up.
- `benches/instr_git.rs` gives Callgrind instruction counts for the keystroke path:
  about 4k for one character; 77k for a 50-line paste.
- Status and diff code is not on a keystroke path. It follows the same rules anyway:
  sorted `Vec`s and `BTreeMap`s instead of hash maps, and one service thread instead of
  shared locks.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Hot crate** | Lints and the alloc test keep the keystroke path allocation-free | `HOT-OK` comments for exceptions; the crate already passes | — | — |
| B. Not hot | — | No lint friction | — | Regressions on the keystroke path unnoticed by `check-hot` |

## Proposal (exact text)

```toml
# perf/hot-crates.toml
# Crates subject to the hot-path code rules in tickets.md §3.4.
# Each listed crate must contain a clippy.toml identical to perf/hot-clippy.toml
# (checked by `cargo xtask check-hot`). Protected path: lead-agent decision only.
crates = ["ide-doc", "ide-index", "ide-search", "ide-proc", "ide-perf", "ide-runtime", "ide-fs", "ide-git"]
```

No `perf/budgets.toml` change is proposed. The gutter cost (about 1 µs) is a tiny share
of the existing `edit.input` budget. A `git.status` budget would need a perf-e2e
scenario first (follow-up).

## Reasoning
1. **Performance.** The keystroke path stays guarded by CI tooling, not only by a test.
2. **Developer experience.** Nothing to change today.
3. **UI polish.** —

## How to overrule
Leave `perf/hot-crates.toml` unchanged; `crates/ide-git/clippy.toml` can stay (it is
harmless) or be deleted.
