# 0182 — Large-file fixtures: a seeded std-only generator shared by xtask and benches, output pinned by SHA-256

**Status:** accepted (lead agent reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-03 (fixture half), under spec §13.0 · **Tickets:** A-03

## Context
A-03 asks for a ≥ 50k-line Elixir file and a 200k-line stress file; `perf/budgets.toml`
also names `large-file-10k` (`edit.open`: "cached 10k-line file to first highlighted
paint", tickets §3.2) and `parse-3k` (`index.reparse`: "3k-line file"). Until now two
separate generators existed: `ide_index::testgen::large_file` (one 90-line module template,
repeated with a new number) and `crates/ide-doc/tests/common/fixture.rs` (a similar copy).
They live in different crates and differ, so "the 50k-line fixture" meant two texts.

## Research
- **Sizes:** 50k lines of realistic Elixir ≈ 1.4 MB, 200k ≈ 5.5 MB; committing them adds
  7 MB to history per revision and makes every edit to them a huge diff.
- **Realism matters for the numbers:** with nine module shapes instead of one, the
  generated 3k file contains 2–3× more `case`/`with`/`receive` blocks per line than
  testgen's, and this is exactly what exposes tree-sitter-elixir's superlinear reparse
  (docs/perf/a-03-fixtures.md, "Findings"): 5–24 ms per keystroke instead of testgen's
  0.11 ms. Real files with that density (Ecto.Changeset, Postgrex.Protocol) behave like
  the generated one, not like testgen.
- **Where the code can live:** xtask must write the files (for editors, comparators and
  `cargo xtask fixtures path`); benches need the text in memory without a fetch step (and
  inside the Valgrind container). A new crate would need dev-dependency edits in each
  product crate's `Cargo.toml`; a std-only source file included with `#[path]` needs none,
  as `crates/ide-fs/tests/common/fixture.rs` already does within a crate.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `fixtures/support/elixir_gen.rs`: SplitMix64-seeded, nine module shapes, std-only, `#[path]`-included by xtask, tests, benches and examples; SHA-256 of each output pinned in the manifest** | Realistic density of the constructs that cost the parser; same bytes everywhere | One source of truth; no fetch needed for benches; a generator change fails `cargo test -p xtask` until re-pinned | Exercises highlighting of heredocs, sigils, HEEx, interpolation | `#[path]` across crates is unusual (documented in fixtures/README.md) |
| B. Commit the files | Same | 7 MB of churn per change | — | — |
| C. Keep testgen as the fixture | Under-represents `case`/`with` blocks; hid the reparse problem | Already there | — | — |
| D. New `iridis-fixtures` crate | Same as A | Cargo.toml edits in every product crate that wants it | — | — |
| E. Concatenate real sources (Elixir stdlib) | Realistic | Needs a download for every bench; output changes with the source version | — | — |

## Decision
Option A. Specs (seed = line target): `parse-3k` (3,049 lines, 85 KB), `large-file-10k`
(10,051 lines, 277 KB), `large-file` (50,025 lines, 1.38 MB), `large-file-200k`
(200,074 lines, 5.51 MB). Shapes: context with Ecto queries and transactions, Ecto
schema/changeset, GenServer, function components with `attr`/`slot`/`~H`, protocol +
`defimpl`, behaviour + `defexception` with implicit `try` (`rescue`/`after`), `__using__`
DSL with `quote`/`unquote`, ExUnit test module, and a utility module with binaries, every
sigil delimiter, `~D`/`~U`, char literals, number forms, nested interpolation,
`try`/`rescue`/`catch`/`else`, `receive … after`, captures and multi-clause `fn`.
`GENERATOR_VERSION` (1) is part of the stamp. `crates/ide-index/tests/fixtures_gen.rs`
checks every spec (and 40 short seeds) for zero error/missing nodes in tree-sitter-elixir
and scanner == tree-sitter; `Code.string_to_quoted!/2` (Elixir 1.20.5) accepts all four
files.

## Reasoning
1. **Performance.** The budgets should be measured on text shaped like real code; this
   generator found a budget-breaking parser behaviour the old one hid.
2. **Developer experience.** No large files in git, no network for benches, one
   definition of each fixture, drift caught by a test.
3. **UI polish.** Varied constructs make the files useful for highlighting and folding
   checks in GUI scenarios.

## Consequences
- `ide_index::testgen` and ide-doc's `fixture.rs` stay (their benches' instruction-count
  baselines depend on them); new measurements use `elixir_gen`. Owners can migrate their
  benches when they next touch them (new bench ids, so the gate shows "new" rather than a
  regression).
- Changing the generator's output needs `GENERATOR_VERSION` + manifest SHA-256 updates.

## How to overrule
Point the manifest at testgen-shaped output (option C) or commit the files (option B).
