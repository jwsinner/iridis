# C-07 formatting: performance

Measured 2026-12-18 on the shared Linux machine (i7-11850H, 16 threads, load average 6–19
from other lanes). Elixir 1.20.5 / OTP 29.2 unless noted, Expert 0.2.6. Release builds
unless noted. GUI runs: `iridis-linux-run:spike` under Xvfb (software rendering). **main**
is ed8423d and **new** is `ticket/c-07-format` after merging it. Decisions: ADRs 0360–0364.

## `format.time`: IDE overhead (proposed budget, ADR 0364)

`cargo run --release -p ide-lsp --example format_overhead`: large-file-10k (10,051
lines), formatter answer simulated deterministically (a third of the lines changed: 2,976
Expert-style whole-line edits, 385 KB of JSON), 200 runs, two invocations:

| Step | p50 | p95 | max |
|---|---:|---:|---:|
| rope → String | 0.05 ms | 0.07 ms | 0.09 ms |
| answer decode + splice (`ide_lsp::apply_formatting`) | 1.79–1.83 ms | 1.87–1.94 ms | 2.2 ms |
| plan (`Reformat::plan`, 1,003 hunks) | 3.05–3.13 ms | 3.16–3.22 ms | 4.2 ms |
| map cursor + apply | 0.23 ms | 0.25 ms | 0.28 ms |
| **format.time** | **5.13–5.24 ms** | **5.29–5.42 ms** | 6.8 ms |
| same file, 5 lines changed | 1.12–1.15 ms | 1.18–1.20 ms | 1.4 ms |

Floor ~1.3 ms (ADR 0364): p95 is ~4× it. Proposed: p95 ≤ 16 ms.

## In the app: the UI-thread step (optimized debug build with the UI driver)

The `format …` log line splits the IDE time into the plan (background) and the editor
step (UI thread: gpui-kit's `replace` plus the highlighter's reparse). 10k-line file:

| Case | Route, formatter time | Plan | Editor step before | Editor step after ADR 0361's split reparse |
|---|---|---:|---:|---:|
| 5 lines spread over the file | Expert 147–635 ms / `mix format` 1.3 s | 0.9–1.6 ms | 95–103 ms | **4.5–5.1 ms** |
| a third of the lines (1,093 hunks) | `mix format` 1.5–2.9 s (hedge won; Expert 5.6–7.4 s) | 2.9–5.7 ms | 118–140 ms | 65–73 ms (above 256 regions: one reparse) |
| umbrella `entry.ex` (28 lines) | Expert 0.6–80 ms, `mix format` 0.37–0.97 s | <1 ms | – | 0.4–0.8 ms total IDE |

Where the 100 ms went (perf, DWARF unwinding, 18 samples inside `apply_reformat`): all
under `ElixirHighlighter::apply` → `ParsedFile::edit_deferred` → `ts_parser_parse`,
reparsing the span from the first change to the last. ide-index alone (release, 15 runs):

| Changed regions | One span edit | Regions (`edit_many_deferred`) |
|---:|---:|---:|
| 5 | 40–42 ms | 0.4–0.6 ms |
| 16 | 47 ms | 0.9 ms |
| 40 | 48 ms | 2.1 ms |
| 77 | 50 ms | 2.8 ms |
| 158 | 50 ms | 4.7 ms |
| 317 | 46 ms | 6.6 ms |
| 1,003 | 49 ms | 46 ms |

## Formatter (external time, tracked)

| Formatter | Case | Time |
|---|---|---|
| Expert | small file, warm | p50 0.8–1.65 ms, max ~3.5 ms |
| Expert | first answer after start | 2.9–3.6 s |
| Expert | 10k lines, a third to fix | 5.6–7.4 s |
| Expert | 10k lines, 5 to fix | 190–250 ms |
| runner (`ide-mix` `format`) | any file | 0.33–0.46 s (a BEAM boot), 0.5–0.56 s on 10k lines |

Gated cells for the runner (`IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test format --
--ignored`): 1.20.5/OTP 29, 1.20.5/OTP 28, 1.19.7/OTP 28, 1.19.7/OTP 27 all pass. 1.18.4 is
outside the supported window (the toolchain resolver refuses it).

## Startup and editor: no regression

`cargo xtask perf-e2e --exe … --scenario launch-empty,ttw-library-cold --runs 5`,
alternating new / main (p50 ms, software renderer):

| Metric | new r1 | main r1 | new r2 | main r2 |
|---|---:|---:|---:|---:|
| `launch.cold` (budget 500) | 75.3 | 75.6 | 74.6 | 75.4 |
| `ttw.s1.cold` | 77.2 | 77.3 | 76.8 | 77.5 |
| `ttw.s2.cold` | 71.1 | 71.1 | 70.7 | 71.4 |

`compile.redundant` 0 in every round. At startup the only new work is reading the setting
on a background thread.

`IRIDIS_PERF_EDIT` (ADR 0153), fixtures/library, alternating (p95 ms):

| Binary | 10k open | 10k `edit.input` work | 10k handled | 50k open | 50k work | 50k handled |
|---|---:|---:|---:|---:|---:|---:|
| main r1 | 27.36 | 6.85 | 1.46 | 31.57 | 9.97 | 6.37 |
| new r1 | 27.06 | 5.77 | 1.68 | 23.28 | 10.26 | 6.24 |
| main r2 | 25.95 | 6.20 | 2.06 | 25.25 | 10.59 | 6.02 |
| new r2 | 28.13 | 6.26 | 1.45 | 29.86 | 9.68 | 5.53 |

The keystroke path gains one `Option::take` in the highlighter (the split hint).

## Reproduce

```sh
cargo run --release -p ide-lsp --example format_overhead
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test format -- --ignored
IRIDIS_EXPERT_TESTS=1 cargo test -p ide-lsp --test format -- --ignored --nocapture
# In the app: the `format <path>: <route> in X ms (IDE Y ms: plan P ms, editor E ms)` log line.
cargo xtask perf-e2e --exe target/release/iridis --scenario launch-empty,ttw-library-cold --runs 5
IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_LINES=10000,50000 target/release/iridis fixtures/library
```
