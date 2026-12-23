# 0815 — Blame: `git blame --porcelain --no-textconv` (`--contents -` for an edited buffer), parsed linearly; budget 10,000-line file p95 ≤ 300 ms off the UI thread on a generated `blame-10k` fixture (proposed)

**Status:** accepted. Lead note (2026-12-23, C-09b merge): the budget was applied unchanged; `blame-10k` is in the manifest as a `harness` fixture (the `generated` kind means an `elixir_gen` spec).
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0810, 0811, 0823 · **Proposes:** `perf/budgets.toml` and `fixtures/manifest.toml` entries (lead-only files)

## Context
"Blame matches `git blame --porcelain` (real repos incl. renames and uncommitted lines)."
Budget: 10,000-line file p95 ≤ 300 ms, off the UI thread.

## Research
- **gix blame** (`gix-blame` 0.21, behind gix 0.91's `blame` feature; not compiled in
  here). It would be a second blame algorithm whose answer must equal git's line for line,
  and git's own options would each need matching: rename detection, `blame.ignoreRevsFile`,
  `.mailmap`, blaming a buffer's text (`--contents`). Git's output is the acceptance test,
  so running git is exact by construction. Not measured: the budget is met without it.
- **`git blame --porcelain`**: one header per group of lines, commit details once per
  commit. `--contents -` blames the buffer text (unsaved edits show as "Not Committed
  Yet", id of zeros). Renames followed as git follows them (`-C`/`-M` not added: the user's
  `blame.*` config applies). `--no-textconv` keeps line numbers those of the text and runs
  no textconv program.
- **Measured** (release, git 2.43, `blame-10k`: 10,075 lines, 121–122 commits in the
  result, one rename; 30 runs after a warm-up; load 9–13):

  | Case | p50 | p95 | max |
  |---|---|---|---|
  | trusted, file | 221.1 ms | 233.8 ms | 255.8 ms |
  | trusted, buffer (`--contents -`) | 221.0 ms | 231.5 ms | — |
  | untrusted, file | 211.7 ms | 223.8 ms | — |
  | untrusted, buffer | 216.1 ms | 224.7 ms | — |
  | parsing only | 1.6–1.8 ms | — | — |

  Nearly all of it is git's own work. Cold runs under heavy load (13 p95) reached 817 ms
  once; the budget is for a warm cache.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `git blame --porcelain --no-textconv [--contents -]`, parsed into per-commit records and three `u32` per line** | p95 234 ms on 10k lines; parse 2 ms | Equals git by construction | Unsaved lines show as not committed | Cost grows with history depth (git's) |
| B. gix-blame | In-process, no process start | Must match git's options one by one | — | Any difference fails the acceptance test |
| C. Incremental blame (`--incremental`) streamed into the gutter | First lines sooner | More states | Gutter fills in out of order | Not needed at this budget |

## Decision
**A.** `ide_git::blame::{blame, parse_porcelain}`. The UI runs it on the background
executor; a newer request for the same file replaces the older one's result.

**Proposed budget** (for `perf/budgets.toml`, lead-only):

```toml
[[budget]]
metric = "git.blame"
fixture = "blame-10k"
percentile = 95
unit = "ms"
threshold = 300.0
```

**Proposed fixture entry** (for `fixtures/manifest.toml`, lead-only): `blame-10k`,
generated (not stored): `crates/ide-git/tests/common/blame_fixture.rs` builds it with the
installed git from the `large-file-10k` text (`fixtures/support/elixir_gen.rs`): 120
commits by five test authors (`test1@example.invalid` … `test5@example.invalid`, fixed
dates, so the ids are the same on every run), each editing 25 lines, every tenth inserting
5 and deleting 3, and a rename (`lib/large_file_10k.ex` → `lib/big/large_file.ex`) at the
middle commit. Measured with `cargo run --release -p ide-git --example blame_timing`.

## Consequences
- `tests/writes.rs::blame_matches_git_with_renames_and_uncommitted_lines` compares every
  line's commit, original line and path with `git blame --line-porcelain`, for a file with
  a rename in its history and for a buffer with unsaved lines.
- Blame runs only on the user's command (Toggle Blame, Blame Line) and after a save of a
  blamed file.

## How to overrule
Swap `blame()` for another engine with the same `Blame` result type.
