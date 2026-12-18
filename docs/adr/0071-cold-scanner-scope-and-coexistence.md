# 0071 — Cold scanner scope; coexistence with tree-sitter

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-10b (T7)

## Context
T7 allows a purpose-built scanner for the cold workspace index while tree-sitter stays for
open buffers. Two indexers now produce `FileSymbols`; this ADR fixes what the scanner
extracts, which path is used where, how the two are kept identical, and where they may
differ.

## Research
- Consumers of `FileSymbols` (A-10): `SymbolTable::add_rows` (modules, functions, specs and
  types, tests), outline (open buffers only), `~H` regions (highlighting of open buffers,
  later HEEx-aware features), mix.exs deps (MX features). Every field is used by the table or
  is cheap to produce once the walk exists, so a reduced fact set would save little and break
  the "same output" property.
- The differential test (`tests/scan_diff.rs`) on 1,102 corpus files (14.3 MB) and the
  fixtures: 0 differences on valid code. 5,000 generated programs and 77 lexical edge cases:
  0 differences. Definition heads without parentheses (`def foo a, b`) were the one
  difference found; the scanner was wrong and now matches tree-sitter.
- Error recovery: tree-sitter inserts `ERROR`/`MISSING` nodes using its LR tables; the scanner
  has no grammar to recover with. Matching tree-sitter's recovery exactly would mean
  reimplementing GLR error recovery.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Scanner extracts the full `FileSymbols`; default engine for `index_workspace`; tree-sitter for open buffers; engine selectable via `IndexOptions::engine`** | Cold index 30–60× faster; open buffers keep incremental reparse | One fact type, one table path; both engines testable side by side | Open buffers keep tree-sitter's error recovery for highlighting and outline | Two implementations of the extraction rules |
| B. Scanner extracts only table rows (modules, functions, specs, tests) | Marginally faster (no `~H`, deps, clause details) | Second, smaller fact type; table code forks | — | Output no longer comparable to A-10 field by field |
| C. Scanner for everything, drop tree-sitter | One parser | — | Loses incremental reparse and error-tolerant highlighting in the editor | Contradicts T7 |
| D. Keep tree-sitter as default, scanner opt-in | No gain by default | — | — | Cold index stays ~240× floor |

## Decision
Option A.

- `Scanner::scan` / `scan_into` produce the same `FileSymbols` as `FileIndexer::index`.
- `index_workspace` uses `IndexEngine::Scanner` by default; `IndexEngine::TreeSitter` stays
  selectable (benchmarks, differential tests, fallback).
- Open documents (`ParsedFile`) keep tree-sitter: incremental reparse, highlighting, outline.
  When a file is opened, its table rows can be refreshed from the tree-sitter facts
  (`remove_file` + `add_file`); both give the same rows for valid code.
- Intentional differences, all on code that is not valid or not seen in the corpus:
  1. *Invalid code:* the scanner extends an unclosed group to the end of the file and unwinds
     a stray closer to its matching opener; tree-sitter builds `ERROR` nodes. Modules after
     the error are still found by both (tested), but nesting and spans can differ.
     `error_nodes` counts the scanner's structural problems (unclosed or stray delimiters,
     unterminated literals) and is 0 exactly when the tokenizer saw balanced input;
     `missing_nodes` is always 0.
  2. *`quote do: …` keyword form at module level:* treated like `quote do … end` (nothing
     inside recorded), as the pruned tree-sitter walk does unless the quoted code contains
     `~H`.
  3. A leading UTF-8 byte order mark is skipped (tree-sitter agrees on the facts; the scanner
     does not count it as an error).

## Reasoning
Performance first: the cold index is the operation the scanner exists for, and the default
must use it. DevX: keeping one fact type means the table, golden dumps and tests are shared,
and every difference is a test failure rather than a design question. Keeping tree-sitter for
open buffers preserves incremental reparse (≤ 2 ms budget) and the editor's tolerance of
half-typed code, which matters more for UI polish than cold-index error recovery: a file with
syntax errors is re-indexed from its open buffer as soon as it is opened.

## Consequences
- `tests/scan_diff.rs`, `tests/scan_props.rs` and `tests/workspace_merge.rs` guard the
  equivalence; the corpus parts need `IRIDIS_CORPUS` (not committed).
- New extraction rules in `extract.rs` must be mirrored in `scan/mod.rs`, or the differential
  tests fail.
- `IndexStats::files_with_errors`/`error_nodes` mean "structural problems" with the scanner.

## How to overrule
Change `IndexEngine`'s default to `TreeSitter` (one line) to make the cold index use
tree-sitter again; or narrow the scanner's output (option B) by skipping fields in
`scan/mod.rs` and relaxing the differential test to the table rows.
