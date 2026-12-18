# `index.reparse`: root cause and fix (ADRs 0200, 0201)

Follow-up to docs/perf/a-03-fixtures.md finding 1 (`index.reparse` p95 6.6 ms on `parse-3k`
against 2 ms) and finding 2 (scanner `not in?`).

**Machine:** the Tier 0 box from a-03 (i7-11850H, 16 threads), shared with other agents'
builds. Load average was 1–11 during the wall-clock runs, so wall numbers are given as
ranges over runs. The instruction counts (Callgrind, `cargo xtask bench instr`) are exact
and are the authoritative comparison.

## Root cause
tree-sitter-elixir lexes `end` as an identifier wherever the keyword isn't a valid
lookahead. Its `[$.body]` conflict forks a "next stab clause" GLR version at each newline in
a clause body. That version reads the closing `end` as an identifier, never fails, and lives
to EOF, so every node built meanwhile is *fragile* and never reused by an incremental
reparse. ADR 0200 has the evidence: parse logs, `perf`, the reuse counters. The problem was
tree-sitter's reparse (4.0 ms of the 4.8 ms keystroke at 3k lines, 14 of 17 ms at 10k), not
ide-index's work. Extraction was the remaining 0.8 ms and grows linearly, which ADR 0201
addresses.

## Instruction counts (Ir, Callgrind)
Base: the pre-fix tree with only the new benchmarks added (`tmp/index-reparse-bench-base` =
d90efca + the bench commit). Head: this branch. `cargo xtask bench instr --package
ide-index --base tmp/index-reparse-bench-base`:

| Benchmark | Before | After | Change |
|---|---:|---:|---:|
| `reparse_one_char.fixture_parse_3k` (edit + symbols: the `index.reparse` operation) | 51,328,378 | 1,680,556 | −96.7% |
| `reparse_deferred_one_char.fixture_parse_3k` (tree only) | 42,145,671 | 974,577 | −97.7% |
| `reparse_deferred_one_char.fixture_large_file_10k` | 144,618,051 | 1,937,606 | −98.7% |
| `reparse_deferred_one_char.case_heavy_1000` (`elixir_gen::case_heavy`) | 3,535,392,441 | 7,286,194 | −99.8% |
| `keystroke_editor_path.fixture_parse_3k` (reparse, folds, 60-line highlight, pair, context) | 52,744,361 | 10,426,115 | −80.2% |
| `reparse_one_char.middle_3k` (testgen, A-10's input) | 8,492,739 | 1,037,027 | −87.8% |
| `reparse_deferred_one_char.middle_3k` | 1,549,026 | 582,611 | −62.4% |
| `extract.whole_3k`, `highlight.window_60_lines`, `instr_scan::*` | — | — | ±0.01% |

## Wall clock, `bench_index -- 400 --fixtures` (p50 / p95, ms; ranges over 2 runs)

| Fixture | `edit` = reparse + symbols | Reparse only | Editor keystroke path | Pause refresh + outline | Cold parse + extract |
|---|---|---|---|---|---|
| **parse-3k** (budget p95 ≤ 2 ms) | 0.07–0.10 / **0.07–0.10: PASS** (was 5.8–6.2 / 6.6) | 0.05 / 0.05 (was 4.8–4.9) | 0.40 / 0.42–0.46 | 0.07 / 0.10 | 12.2–12.3 / 12.4–12.6 (was 17–17.6) |
| large-file-10k | 0.22–0.25 / 0.23–0.28 (was 25–29 / 31–33) | 0.11 / 0.12–0.14 (was 22–26) | 0.41–0.43 / 0.43–0.46 | 0.15 / 0.16 | 41–47 / 45–51 (was 58–63) |
| large-file (50k) | 1.6–1.8 / 1.7–2.9 (was 168–211 / 226–246) | 0.82–0.83 / 0.93–1.5 (was 158–172) | 1.23 / 1.36–1.93 | 1.09 / 1.13 | 232–246 / 241–262 (was 297–343) |
| large-file-200k | 10–37 / 12–40 (was 1,020–1,080) | 9–17 / 14–19 (was 836–899) | 9–21 / 11–23 | 18 / 22 | 0.97–1.05 s (was 1.50–1.54 s) |

"Editor keystroke path" is what ide-ui does per keystroke (ADR 0150): `edit_deferred`,
`folds_into` for the edited line, `highlight` of the 60 lines around it, `matching_pair`
and `context_at`. "Pause refresh" is `refresh_symbols` + `outline_into` after a keystroke in
a function body: edit-local (ADR 0201). The full extraction (open, reload, or fallback) is
0.65 ms at 3k, 2.1 ms at 10k, 15–18 ms at 50k and 78–136 ms at 200k.

Real files (reparse only, one character in a function name mid-file, p50 of 21, ms):

| File | Lines | Before | After |
|---|---:|---:|---:|
| postgrex `protocol.ex` | 3,867 | 11.1 | 0.26 |
| ecto `changeset.ex` | 4,468 | 9.2 | 0.21 |
| elixir_sense `binding.ex` | 3,166 | 10.2 | 0.49 |
| elixir_sense `compiler.ex` | 3,375 | 9.0 | 0.21 |
| decimal `decimal.ex` | 3,634 | 7.4 | 0.68 |
| elixir-ls `server.ex` | 3,043 | 6.0 | 0.09 |
| debug adapter `server.ex` | 3,459 | 3.8 | 0.13 |
| `phoenix_component.ex` | 3,616 | 0.70 | 0.14 |
| ecto `query.ex` | 3,106 | 0.17 | 0.12 |

## What's left
- **Sibling walk.** A reparse still visits every sibling at each level on the path to the
  edit: the separator newline after each form is re-lexed, so the balanced repeat nodes
  aren't reused. That's about 1 µs per sibling, and it is all of the remaining reparse cost
  on the generated 50k file (910 top-level modules) and 200k file (3,600). Real files have a
  handful of top-level forms and at most a few hundred functions per module. Draft upstream
  report: docs/upstream/tree-sitter-elixir-reparse.md §2.
- **Outline at 200k.** At 200k lines the pause refresh is dominated by `outline_into`
  sorting ~100k rows (18–22 ms).
- **Cold parse.** About 4 µs per line (tree-sitter), no longer superlinear. B-02's
  first-screen parse plus background full parse covers file open.
- **Grammar gaps** (finding 3): `~S(\\)` and trailing commas in map/struct updates; upstream
  report §3. Unchanged by this work: same 3 files.

## Scanner (`not in?`)
`not in` is now taken as one operator only when a token ends after `in` (tree-sitter's
`is_token_end`). Regression test `scan::tests::not_followed_by_in_question_call`. The CI
step, run locally:

```text
IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
  cargo test --release -p ide-index --test scan_diff -- --ignored --nocapture
scan_diff: 4525 files, 29297303 bytes, 0 differing, 5 differing with tree-sitter errors
```

The 5 are the 3 grammar-gap files and 2 deliberate syntax-error test inputs in elixir-ls.

## Reproduce
```text
cargo xtask fixtures fetch
cargo run --release -p ide-index --example bench_index -- 400 --fixtures
cargo xtask bench instr --package ide-index
IRIDIS_CORPUS=… cargo test --release -p ide-index --test reserved_end -- --ignored --nocapture
IRIDIS_CORPUS=… cargo test --release -p ide-index --test incremental -- --ignored --nocapture
```
