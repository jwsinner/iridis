# A-03 — Budgets re-measured on the real fixtures

Ticket A-03 (fixture half) · Fixtures: `fixtures/manifest.toml`, ADRs 0180–0183 ·
Product code (`crates/*/src`) unchanged; only examples were taught to find the fixtures.

**Machine (Tier 0, informational per tickets §3.5):** Intel i7-11850H, 8 cores / 16 threads,
32 GiB RAM, Ubuntu, Linux 6.8, rustc 1.100.1, release profile. **Heavily loaded:** load
average 8–25 during every run (other agents' builds). Wall-clock numbers below carry
easily ±30%; each figure is the median of several runs, with the range across runs in
parentheses. The instruction-count benches still run on their synthetic inputs (ADR 0184
says why no fixture-backed ones were added yet), so no instruction counts are new here.

**Fixtures measured** (`cargo xtask fixtures fetch`):

| Fixture | What | Files indexed (with deps) | Bytes |
|---|---|---|---|
| `phoenix-with-deps` | hexpm @ `3403e0a5`, 156 Hex/git deps | 2,868 `.ex`/`.exs` | 20.2 MB |
| `umbrella-with-deps` | elixir-ls @ `45d989ac`, 16 deps | 1,657 | 9.1 MB |
| `parse-3k`, `large-file-10k`, `large-file`, `large-file-200k` | generated (ADR 0182) | 1 each | 85 KB · 277 KB · 1.38 MB · 5.51 MB |

Reproduce (each example prints `skip: …` for a fixture that isn't fetched):

```text
cargo xtask fixtures fetch
cargo run --release -p ide-fs     --example walk_ratio                 # fs.walk
cargo run --release -p ide-index  --example corpus                     # index.cold
cargo run --release -p ide-search --example search_report -- quickopen --no-pad
cargo run --release -p ide-search --example search_report -- project [--all]
cargo run --release -p ide-doc    --example open_report                # edit.open, core share
cargo run --release -p ide-index  --example bench_index -- 400 --fixtures   # index.reparse
```

## Summary

| Budget | Limit | Measured on its fixture | Verdict |
|---|---|---|---|
| `fs.walk` | ≤ 3× floor | **2.11×** (1.02–2.16), phoenix-with-deps | met; margin smaller than on the synthetic trees (1.5×) |
| `index.cold` | ≤ 3× floor | **1.77×** (1.29–1.94), phoenix-with-deps, scanner engine | met |
| `search.quickopen` | p95 ≤ 16 ms | **3.2 ms** (3.18–3.45) on its 38,777 real candidates | met |
| `search.project` | ≤ 2× ripgrep | **0.2×** project files; **0.35–0.75×** deps included | met |
| `edit.open` (core share) | p95 ≤ 16 ms | **0.1 ms** (0.09–0.20) to open large-file-10k in ide-doc | core share met; paint not measured |
| `index.reparse` | p95 ≤ 2 ms | **6.6 ms** (6.41–6.64, 2 runs × 3 edit positions) on parse-3k | **FAILS** — see Findings |
| `mem.idle`, `edit.input` | — | not measured: need the GUI on the fixture | — |

## fs.walk — `walk_ratio`, 5 runs

Walk with the default options (deps/_build listed lazily, ignored files dropped) against
the getdents floor on the same tree.

| Tree | Entries walked | Floor ms | Walk ms | Walk ÷ floor, median (range) |
|---|---|---|---|---|
| phoenix-with-deps | 1,689 (2,092 listed), 201 dirs | 0.67–3.13 | 1.44–3.31 | **2.11** (1.02–2.16) |
| umbrella-with-deps | 1,254 (1,591 listed), 168 dirs | 0.57–1.24 | 1.08–2.42 | **1.93** (1.92–1.98) |
| phoenix-660 (synthetic, B-03) | 10,061 | 4.25–11.25 | 6.77–17.24 | 1.57 (0.92–1.74) |
| umbrella-10x660 (synthetic) | 100,596 | 60.8–120.4 | 94.6–128.3 | 1.48 (1.07–1.56) |

The real trees are small (≈ 1.5 ms), so the walker's fixed costs (ignore-file setup,
the matcher, the first `stat`s) are a bigger share than on the synthetic trees: **2.1×, not
1.5×**. Still within 3×, with ≈ 1 ms of absolute headroom. Expanding deps as well
("walk+deps", 4.4–13.7 ms) is not what the budget measures.

## index.cold — `corpus`, 3 runs, 16 threads

Whole fixture including `deps/`, against the A-10b floor (walk + read + 1-byte scan).

| Fixture | Floor ms | Scanner total ms | Achieved ÷ floor, median (range) | tree-sitter engine |
|---|---|---|---|---|
| phoenix-with-deps (37,289 rows) | 9.6–10.1 | 12.95–19.5 | **1.77×** (1.29–1.94) | 39–48× |
| umbrella-with-deps (15,597 rows) | 4.2–4.3 | 8.1–8.9 | **1.94×** (1.81–2.14) | 74–77× |

Single-thread scanner: 359–394 MB/s; tree-sitter parse + extract: 6.9–7.3 MB/s.

## search.quickopen — `search_report quickopen`, 3 runs

Candidates are built from the fixture itself: its project paths plus the symbol labels
`index_workspace` extracts (deps included, as the product does).

| Candidate set | Candidates | All keystrokes p95 | First keystroke p95 | Peak RSS |
|---|---|---|---|---|
| phoenix-with-deps, real only (`--no-pad`) | 38,777 (1,488 paths + 37,289 symbols) | **3.2 ms** (3.18–3.45) | 2.3–2.9 ms | 20.5 MiB |
| phoenix-with-deps padded to 50k (B-04 method) | 50,000 | 4.0 ms (4.0–4.1) | 2.4–2.8 ms | — |
| phoenix + umbrella, real only | 55,460 | 4.8 ms (4.6–4.8) | — | 28 MiB |

≈ 4.6× under the budget. B-04's 3.3 ms on its synthetic set holds on real names.

## search.project — `search_report project`, 3 runs × 20 queries

ide-search's `ProjectSearch` against the `rg` 16.0.0 CLI over the same file list; match
counts equal `rg -o` counts for every query.

| Scope | Corpus | ide-search | rg | Ratio, range |
|---|---|---|---|---|
| project files (deps/_build excluded, the default) | 1,477 files, 27 MB | 1.7–2.4 ms | 8–13 ms | **0.16–0.24×** |
| `--all` (deps included, `rg --no-ignore --hidden -g '!.git'`) | 5,041 files, 105.8 MB | 7.2–8.3 ms | 10.6–21 ms | **0.35–0.75×** |

At this size the `rg` process start-up dominates its time; B-05's 0.94–1.00× on 1.6 GB is
the throughput comparison. Met either way.

## edit.open — `open_report`, 3 runs (core share only)

The budget is "cached 10k-line file to first highlighted paint", which needs the GUI. This
measures what ide-doc contributes: reading the cached file and building the document.

| Fixture | `fs::read` (floor) | `open_headless` p50 / p95 | `open_viewed` p50 |
|---|---|---|---|
| large-file-10k | 0.009–0.011 ms | 0.09–0.11 / 0.09–0.20 ms | 0.05 ms |
| large-file (50k) | 0.07 ms | 0.50 ms | 0.26 ms |
| large-file-200k | 0.27 ms | 2.15 ms | 1.25 ms |

Highlighting the first 60-line window costs 0.14–0.30 ms on these files (below). The
first paint's parse, if the GUI parses the whole file before painting, does **not** fit:
see the next section.

## index.reparse — `bench_index --fixtures`, 2 runs

`ParsedFile` (tree-sitter-elixir 0.3.5, tree-sitter 0.27): one-character edit, incremental
reparse and re-extraction of symbols. n = 400 for parse-3k and 10k, 40 for 50k, 10 for 200k.

Each cell gives run 1 / run 2. "Edit + re-extract p95" is the worst of the three edit
positions (start, middle, end).

| Fixture | Cold parse + extract p50 | Edit + re-extract p50 | Edit + re-extract p95 | Reparse only p50 (middle) | Highlight 60 lines p50 |
|---|---|---|---|---|---|
| **parse-3k** (budget p95 ≤ 2 ms) | 17.6 / 17.0 ms | 5.8–6.2 ms | **6.59 / 6.64 ms: FAIL** | 4.9 / 4.8 ms | 0.14 / 0.15 ms |
| large-file-10k | 58 / 63 ms | 25–29 ms | 31.2 / 32.9 ms | 26 / 22 ms | 0.30 / 0.31 ms |
| large-file (50k) | 343 / 297 ms | 168–211 ms | 246 / 226 ms | 172 / 158 ms | 0.40 / 0.43 ms |
| large-file-200k | 1.54 / 1.50 s | 1.02–1.08 s | 1.22 / 1.12 s | 836 / 899 ms | 0.40 / 0.39 ms |

Over 3k lines `index.reparse` has no budget, but a keystroke on a 10k-line file costs about
two frames and one on the 50k file costs 12. Highlighting the visible window stays under
0.5 ms at every size.

## Findings

### 1. `index.reparse` fails on realistic code (p95 6.6 ms vs 2 ms on parse-3k)

**Resolved** (ADRs 0200, 0201; docs/perf/index-reparse.md): p95 0.10 ms on parse-3k.

A-10 measured 0.11 ms on `ide_index::testgen`, whose modules have few `case` blocks. The
generated fixtures (ADR 0182) have the density real code has, and reparse cost grows with
the number of `do`-blocks that contain **stab clauses** (`case`/`cond`/`receive`/`with …
else`/implicit `try` inside `def … do`). With many of them, tree-sitter-elixir's parse is
superlinear and an incremental reparse reuses almost nothing. `fn x -> y end` is not
affected.

Minimal repro: one module, N functions each `def fN(x) do case x do y -> y end end`.

| N | Lines | Cold parse | Reparse after a 1-char edit |
|---|---|---|---|
| 100 | 603 | 8.3 ms | 6.6 ms |
| 300 | 1,803 | 53 ms | 43 ms |
| 1,000 | 6,003 | 556 ms | 495 ms |
| 1,000, no `case` | 6,003 | 9.0 ms | 0.44 ms |

Real files from the fixtures (1-char edit in a function name mid-file, reparse only):
`postgrex/protocol.ex` (3,867 lines, 167 case-like blocks) 20.2 ms ·
`ecto/changeset.ex` (4,468 lines, 65) 10.6 ms · elixir_sense `binding.ex` 15.3 ms,
`compiler.ex` 12.3 ms · `decimal.ex` 8.8 ms · elixir-ls `server.ex` 7.0 ms, debug
adapter `server.ex` 4.3 ms. Few such blocks: `phoenix_component.ex` 0.76 ms,
`ecto/query.ex` 0.19 ms. So real projects contain files that miss the budget by 2–10×.

For ide-index's owner (not done here; product code was out of scope):
- report upstream to tree-sitter-elixir with the repro above (the grammar's external
  scanner / stab-clause conflict resolution is the likely cause);
- per keystroke, extract symbols with the linear `Scanner` (≈ 360 MB/s, ≈ 0.25 ms for
  85 KB) and keep tree-sitter for the visible window's highlighting (0.14–0.40 ms for 60
  lines even on the 50k file), or re-parse only the enclosing top-level form;
- the budget fixture `parse-3k` now shows the problem; `perf/budgets.toml` is unchanged.

### 2. Scanner disagrees with tree-sitter on `not in?(…)`

**Fixed** (docs/perf/index-reparse.md): `scan_diff` now reports 0 differing files.

The differential test (`scan_diff`) over both fixtures (4,525 files, 29.3 MB): one file
differs, `deps/phoenix_pubsub/lib/phoenix/tracker/state.ex`. Repro:
`def f(x), do: not in?(x, 1, 2)` — the scanner lexes `not in` as the `not in` operator
when `in?` is a function name, and reports 2 errors where tree-sitter reports none.

### 3. tree-sitter-elixir reports errors on a few valid files

`telemetry_metrics_prometheus_core/lib/core/exporter.ex` (2 missing nodes) and
`erl2ex_vendored/lib/erl2ex/convert/{context,headers}.ex` (1 error each) parse with
Elixir 1.20.5 (`Code.string_to_quoted!/2`), so these are grammar gaps (two other umbrella files are deliberate test inputs
with syntax errors). They don't change the extracted rows.

### 4. fs.walk margin is smaller on small real trees

2.1× floor instead of 1.5×; see above. Not at risk, but the nightly run should measure it
on the fixture (ADR 0184) rather than on the synthetic trees.

## Not measured

- `mem.idle` (150 MiB, phoenix-with-deps) and `edit.input`/`edit.open` end to end need the
  GUI on the fixture; quick-open's whole data set peaks at 20.5 MiB RSS for reference.
- `launch.cold`, `compile.redundant`: fixtures unchanged (`empty`, `e2e-suite`).
- The comparator half of A-03.
