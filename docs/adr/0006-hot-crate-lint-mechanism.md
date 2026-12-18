# 0006 — How hot-crate code rules are enforced

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-01

## Context
tickets.md §3.4 requires clippy to reject `HashMap`/`HashSet` with `String` keys, locks and
formatting in loops in hot crates, and A-01's acceptance test is "a PR using
`HashMap<String, _>` in a hot crate fails clippy".

## Research
- Clippy reads `clippy.toml` from the crate's own directory first, then parent directories, so
  per-crate rules are possible; there is no per-crate section in one shared file.
- `disallowed-types` matches a type path, not its generic arguments, so `HashMap<String, _>`
  cannot be singled out from `HashMap<u32, _>`.
- Symlinked `clippy.toml` files break on Windows checkouts without developer mode.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Ban `std::collections::HashMap/HashSet`, `std::sync::Mutex/RwLock` and `format!` in hot crates; per-crate copy of `perf/hot-clippy.toml`, drift checked by `cargo xtask check-hot` | Strictest; forces interned IDs and sorted arrays | Each justified exception needs an `#[allow]` with a `// HOT-OK:` reason | — | Some false positives (e.g. `HashMap<u32,_>`) |
| B. Custom lint (dylint) matching `HashMap<String, _>` | Precise | Nightly-only tooling, slower CI, harder for contributors | — | Maintenance |
| C. Review only | Weakest | Easiest | — | Regressions slip through |

## Decision
Option A. Hot crates: `ide-doc`, `ide-index`, `ide-search`, `ide-proc` (`perf/hot-crates.toml`).
`ide-ui` render paths are not linted by clippy, because the UI framework's own APIs need
formatting and maps throughout; they are covered by allocation tests and review instead.

## Reasoning
Performance first: the stricter ban costs a few justified `allow`s but catches every
string-keyed map. Developer experience: stable toolchain, a clear error message naming the
rule, and one canonical file to edit.

## Consequences
Exceptions use `#[allow(clippy::disallowed_types)] // HOT-OK: <reason>`. Adding a crate to
the hot list means adding it to `perf/hot-crates.toml` and copying the file.

## How to overrule
Edit `perf/hot-clippy.toml`, run `cargo xtask check-hot` after copying it.
