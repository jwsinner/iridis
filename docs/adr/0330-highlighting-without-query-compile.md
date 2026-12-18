# 0330 — Highlighting without a run-time query compile: `highlights.scm` as Rust rules over the tree, the query engine kept as the test oracle

**Status:** accepted (lead, at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-05, under spec §13.0 · **Tickets:** P-05

## Context
ide-index highlighted with tree-sitter's query engine over tree-sitter-elixir's bundled
`highlights.scm` (38 patterns) and tree-sitter-heex's (10), plus a `(sigil) @sigil` query to
find `~H` regions (ADR 0009). `tree_sitter::Query::new` for the Elixir query takes 82–99 ms
on this laptop (95 ms in an idle moment, 125–180 ms under load), every launch. ADR 0110 moved it
to a startup thread, but on the Intel iGPU the window is ready ~50 ms after launch, and then
waits for the compile: the first screen of an Elixir file showed at ~105 ms (lead's
measurement, P-05 ticket).

Spec §3 asks what the hardware must do. Highlighting one screen means visiting a few thousand
syntax nodes and writing a few hundred spans: tens of microseconds. Nothing about it needs
~300 million cycles of query analysis first.

### Why `Query::new` is slow
The cost is not the 4 KB of S-expressions. `ts_query_new` analyses every pattern against the
grammar's parse tables (`ts_query__analyze_patterns`: which parse states can reach each step,
to reject impossible patterns and mark steps definite). tree-sitter-elixir has large tables,
so even a one-pattern query is expensive. Measured on this machine, release build, under load,
three runs:

| Query | `Query::new` |
|---|---:|
| `(identifier) @v` | 13.6–19.3 ms |
| `["do" "end"] @k` | 8.0–14.0 ms |
| `(sigil) @s` | 8.3–17.4 ms |
| `(call target: (identifier) @f)` | 14.6–29.8 ms |
| the full `highlights.scm` | 125–179 ms |

So a smaller or split query cannot get under a millisecond.

## Decision
- **Rules, not a query.** `crates/ide-index/src/highlight/rules.rs` writes each of the 48
  patterns as Rust code over the syntax tree.
  - Node kinds are classified through a table indexed by kind id, built from the grammars'
    symbol names. All kinds sharing a name and named-ness map to the same class, as the query
    compiler resolves names. Field ids come from `field_id_for_name`. The tables take ~25 µs
    to build, once per process.
  - One pre-order walk visits the nodes that intersect the requested range. It descends with
    `goto_first_child_for_byte` and stops at the first sibling past the range.
  - At each node, the rules rooted at its kind run. They look at children in sibling order
    with the same cursor, and leave it where they found it. Each rule emits the captures the
    query would emit, tagged with the query's **pattern index**.
  - The painter is unchanged: sort by (node start, node end descending, pattern), paint, and
    run-length encode. So tie-breaks are the same: the inner node wins, then the later pattern
    (tree-sitter-highlight's semantics).
- **Query semantics reproduced** (tree-sitter 0.27 `query.c`; all 48 patterns are rooted,
  checked with `Query::is_pattern_rooted`):
  - the cursor starts a match at every node of the root kind that intersects the range, so
    the output is the whole file's captures clipped to the range;
  - child steps match direct children in sibling order, not necessarily adjacent;
  - `_` matches any node except `ERROR`;
  - a trailing `.` anchor fails if any later *named* sibling exists, comments included
    (`has_later_named_siblings` counts extras);
  - `#match?` and `#any-of?` work on node text: `^_` is a first-byte test, `^[sS]$` and
    `^[rR]$` are exact one-byte names.
- **`~H` regions** come from the same walk: sigil nodes intersecting the range, in source
  order, as the old `(sigil)` query yielded them. The HEEx layer (per-version tree cache,
  painting) is unchanged and uses the HEEx rules.
- **The cursor is reused across calls.** tree-sitter allocates a cursor's stack when a cursor
  is created; `ts_tree_cursor_reset` keeps it. The highlighter stores one `TreeCursor` with
  its lifetime erased and resets it to the current tree's root before every use. This is two
  `transmute`s, with the safety argument in `highlight.rs`. Steady-state highlighting stays at
  zero Rust and zero C allocations (`tests/alloc.rs`).
- **The query engine is the test-only oracle.** `highlight/oracle.rs` (`#[cfg(test)]`) keeps
  the old code: the three queries and the capture loop. `Highlighter::query_oracle()` paints
  its captures through the same painter. `highlight/oracle_tests.rs` requires identical spans
  on:
  - an all-patterns snippet: whole, short windows from every 7th byte, and 120 broken
    variants. Every `HighlightKind` the theme maps must occur;
  - `testgen::large_file`;
  - all 115 `.ex`/`.exs` fixtures: whole, 60-line windows, random byte ranges, and 9 broken
    variants each (truncated, a span deleted, a token such as `do`, `"`, `#{`, `~H"""<div`
    inserted), for `ERROR` trees;
  - all 2,868 `.ex`/`.exs` files of `phoenix-with-deps`, deps included: 19,844 comparisons.
    The test is skipped with a note when the fixture is not fetched.

  The oracle also asserts the pattern counts (38/10), so a grammar bump that changes
  `highlights.scm` fails loudly. tree-sitter-elixir is pinned exactly (ADR 0200).
- **API unchanged.** `HighlightKind`, `HighlightSpan`, `Highlighter::{new, highlight,
  highlight_tree}`. `prepare_highlighting()` stays and now builds the tables (µs). ide-ui no
  longer spawns its startup thread for it.

### Sensitivity check
The oracle tests do catch rule mistakes. Five deliberate breakages each failed:
- the field rule dropped;
- the trailing-anchor check removed;
- the doc `@` capture dropped;
- the HEEx component `.` dropped;
- (control) the `ERROR` wildcard guard removed. No input has an `ERROR` node in an operator
  field, so this one stays covered by reasoning only.

## Measurements
Instruction counts (Callgrind, `cargo xtask bench instr --package ide-index`, base = this
branch's first commit: main plus the new benches):

| Benchmark | Base (Ir) | New (Ir) | Change |
|---|---:|---:|---:|
| `highlight_cold.first_screen_3k` (first highlight in a process: preparation + `Highlighter::new` + 60 lines) | 1,138,557,262 | 654,431 | −99.94% |
| `highlight.window_60_lines` (steady state) | 2,930,521 | 702,302 | −76.0% |
| `highlight.heex_component` (whole `~H` component file) | 917,893 | 190,885 | −79.2% |
| `keystroke_editor_path.fixture_parse_3k` (edit + reparse + folds + highlight + context) | 10,419,139 | 6,995,049 | −32.9% |
| every other ide-index bench | | | within ±0.06% |

Wall clock: `prepare_highlighting` 22–26 µs, `Highlighter::new` ~1 µs, under load. A 60-line
window in the middle of a 3k-line file takes 50–57 µs with the rules and 280–338 µs with the
query engine (`perf stat`: 0.7M vs 3.0M instructions per call). The instruction counts above
are the evidence: the machine was at load 30+.

The `highlight` and `highlight_cold` benches return their inputs, so dropping the parsed file
is not counted. Before this change the `highlight` bench counted the drop, which made it
5.2M Ir of `free`/`malloc_consolidate` noise; it now measures only the highlight.
`keystroke_editor_path` still drops its file, so part of its change is heap layout.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Rust rules over the tree, query engine as test oracle** | Startup 0.65M instructions (~0.2 ms) instead of 1,139M; per-frame −76% | Changing highlighting means editing Rust, not `.scm`; the oracle test pins equality, and a grammar bump that changes the query fails the test | Identical spans; first screen highlighted in the first frame |
| B. Build the query at compile time | — | **Not possible with tree-sitter's API:** there is no serialise/deserialise for `TSQuery`; `ts_query_new` is the only constructor and its layout is private to `query.c`. It would need a patched fork of tree-sitter | — |
| C. First screen from the A-10b cold scanner's tokens, the query compiled in the background | First screen fast, but ~95–180 ms of CPU on every launch (more on small machines), and a second full highlight pass | Two highlighters to keep consistent | The scanner's tokens are coarser (no def-name, field or pipe-target classes), so colours change under the user after ~100 ms |
| D. A smaller or split query | Even a one-pattern query costs 8–30 ms (table above) | Same `.scm` workflow | Fewer classes or still late |
| E. Keep the compile on a startup thread (ADR 0110, status quo) | File visible ~50 ms after the window on a GPU | No change | Unhighlighted or late first screen |
| F. A generic matcher for the `.scm` subset, run on its own engine | Close to A at run time; parsing the `.scm` costs µs | Edits stay in `.scm`, but it is a query engine to maintain, with its own semantics drift risk | Same as A |

A is the fastest and the most direct. F was the runner-up: it would keep `.scm` editing, but
it is a second query engine whose subset semantics need the same oracle anyway, and the rules
are ~840 lines, comments included. If a future grammar bump changes many patterns, F is the path to revisit.
