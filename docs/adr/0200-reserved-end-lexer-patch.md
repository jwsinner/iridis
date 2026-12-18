# 0200 — tree-sitter-elixir: `end` lexed as a reserved word by a load-time lexer patch

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent (Claude) under spec §13.0 · **Tickets:** A-10 (`index.reparse`), A-03 finding 1, B-02

## Context
A-03 measured `index.reparse` (p95 ≤ 2 ms on `parse-3k`) at 6.4–6.6 ms. A one-character
edit got superlinearly slower with the number of `def … do case … end end` functions: 495 ms
at N = 1000 against 0.44 ms without the `case`. Real files took 4–20 ms (postgrex
`protocol.ex` 20 ms), and a keystroke cost about 30 ms on `large-file-10k`, 210 ms on the 50k
file and 1 s on the 200k file. B-02 (ADR 0150) reparses on every keystroke on the UI thread.

## Research (evidence)
Each phase was measured separately (`examples/bench_index.rs`; Callgrind via
`cargo xtask bench instr`; `perf record`; tree-sitter's parse log).

- **The cost is tree-sitter's reparse, not ide-index.** On `parse-3k` the reparse alone took
  4.0 ms and extraction 0.8 ms; on 10k, 14 ms and 3.3 ms. Under `perf`, the reparse lexes
  the whole rest of the file (`ts_lex`, `stack__iter`, `ts_subtree_*` at the top).
- **A phantom GLR version.** The grammar's `[$.body]` conflict ("after `pattern -> expr` and
  a newline, does the body continue or does the next clause start?") forks a stack version
  at every newline in a clause body. The "next clause" version should die at the block's
  `end`, but tree-sitter's lexing is context-aware: in that parse state the `end` keyword is
  not a valid lookahead and `identifier` is, so the DFA returns `end` as an identifier. The
  version then reads `end end def f1(x) do …` as nested calls without parentheses and lives
  until EOF (log: `recover_eof`, `select_smaller_error`). Two-function repro: version 1 stays
  alive from line 4 to EOF.
- **Why that kills reuse.** `ts_parser__reduce` marks a node fragile when other versions
  exist (`has_competitors`), and `ts_parser__reuse_node` never reuses a fragile node. With a
  phantom alive from the first `case` to EOF, nothing after it is reusable: on `parse-3k`
  4,337 `cant_reuse_node_is_fragile` in one reparse, 3,953 of 7,099 parse steps with more than
  one version.
- **Why the cold parse is superlinear.** Up to six versions are kept (`MAX_VERSION_COUNT`),
  and at EOF the phantom's O(n)-deep stack is torn down: `perf` on N = 2000 puts 90% of the
  time in `ts_parser__accept` (`ts_subtree_summarize_children`, `ts_subtree_release`,
  `ts_subtree_array_copy`).
- **Elixir reserves `end` everywhere.** `Code.string_to_quoted` rejects `end = 1` and `@end`.
  After a dot (`x.end`) it's allowed, and the grammar's `_remote_dot` already accepts the
  `end` keyword token there (aliased as an identifier), so a lexer that always returns the
  keyword for the text `end` loses nothing.
- **Upstream** (elixir-lang/tree-sitter-elixir, Apache-2.0): 0.3.5 is the latest release;
  `main` (2dbaf8f, 2026-12-14) has the same `identifier`/`end` rules and no `word`/`reserved`.
  Issue #13 ("TS is slow when parsing elixir files", 2021) is closed without this cause.
- **tree-sitter's own remedy** is reserved words (`word` + `reserved`, tree-sitter ≥ 0.25,
  ABI 15). Using it means regenerating the 12.8 MB `parser.c` with the tree-sitter CLI.
  Fetching and running the CLI binary was blocked in this environment, and a regenerated
  grammar would be a vendored fork.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| **A. Load-time lexer patch: wrap the grammar's `lex_fn`; an identifier token whose text is exactly `end` becomes the `end` keyword** | Root cause removed: parse-3k reparse 42.1 M → 1.0 M instructions (−97.6%), case-heavy N=1000 3,535 M → 7.7 M (−99.8%); cold parse of that shape 528 → 13 ms | ~250 lines of Rust (`src/grammar/reserved_end.rs`), unsafe FFI over tree-sitter's stable `TSLexer` and the ABI-14 `TSLanguage` layout, checked at startup; crates.io grammar unchanged | Invalid code recovers closer to Elixir (an unfinished file's `end` closes the right block) | Breaks only if the grammar's ABI/layout changes, and then it falls back to the unpatched grammar and a test fails |
| B. Fork tree-sitter-elixir: `word: $ => $.identifier`, `reserved: { global: ['end'] }`, regenerate | Same effect, no runtime wrapper | 13 MB vendored `parser.c`, a CLI and Node to regenerate, `word` changes keyword lexing for every keyword (more risk), merge work on every upstream release | Same | Needs the CLI (not available here); upstream may take the fix later |
| C. Per keystroke, symbols from the linear `Scanner` and tree-sitter only for the visible window | Scanner ≈ 0.25 ms for 85 KB, but still 3.8 ms at 50k lines; folds, brackets and context need a tree too, so the window parse would need context from outside it | Two parsers per open file; the window parse has no reliable start state (heredocs, sigils, `do` blocks crossing the window) | Highlighting wrong near window edges | Doesn't fix the cold parse |
| D. Reparse only the enclosing top-level form, or chunk the document into separately parsed forms | Bounded by the form size; a 4k-line module is one form | Several trees per document; queries, folds, brackets, `tree()` rewritten for chunks | Seams at chunk borders | Large rewrite of ide-index's open-document side |
| E. Report upstream and wait | Nothing now | — | — | The budget stays failed |

## Decision
Option A, plus E (upstream report: `docs/upstream/tree-sitter-elixir-reparse.md`).

`Grammar::build` copies the bundled `TSLanguage` and swaps `lex_fn` for a wrapper. The wrapper
gives the generated lexer a proxy `TSLexer` that forwards `advance`, `mark_end`, `eof`,
`get_column` and `is_at_included_range_start` and records whether the characters consumed
since the token started are `e`, `n`, `d`. If the lexer returns the `identifier` regex token
(`identifier_token1`) and the text is exactly `end`, the wrapper returns `end` instead. In
every state where `end` is valid, the DFA already returns the keyword, so valid code parses
the same. In a phantom "next clause" version the keyword is a syntax error, and that version
is dropped at the block's `end` instead of at EOF.

Guards: ABI version 14, symbol/state/field counts matching the `Language` API,
`keyword_capture_token == 0` (no keyword extraction to interact with), and both symbols found
by name. If any guard fails, `elixir_language()` is the unpatched grammar,
`elixir_language_is_patched()` returns false, and `tests/reserved_end.rs::patch_is_applied`
fails, so an upgrade can't slip through unnoticed.

## Reasoning
1. **Performance.** This removes the cause rather than working around it: incremental
   reparse is back to tree-sitter's design cost, and the cold parse of stab-clause-heavy files
   is linear again (`parse-3k` cold parse + extract 17 → 12 ms; 10k 58–63 → 41–48 ms). The
   wrapper adds one indirect call per lexed character. No benchmark regressed;
   `testgen` 3k reparse fell from 1.55 M to 0.61 M instructions.
2. **Developer experience.** The crates.io grammar stays a normal dependency (no vendored
   13 MB file, no CLI or Node in the build). The patch is one file with its reasoning in
   comments. Correctness is checked on real code: `tests/reserved_end.rs` compares every
   node (kind, field, range, missing) of patched and unpatched trees on the committed
   fixtures, the generated large files and, opt-in, the 4,525 files of `phoenix-with-deps` +
   `umbrella-with-deps`: **0 valid files changed**. Option B would be the cleaner end state
   if upstream adopts reserved words: then this file is deleted.
3. **UI polish.** Highlighting, folds and breadcrumbs stay correct on valid code. On invalid
   code the recovery is closer to Elixir's: in the golden `incomplete_mid_edit.ex`, the
   last `end` now closes `Nested` (span 23:3–25:6, was its head only). One golden file
   changed for this.

## Consequences
- `index.reparse` on `parse-3k`: p95 **6.6 → 0.07 ms** for the reparse, 0.10 ms with symbols
  (with ADR 0201). Editor keystroke path (reparse, folds, 60-line highlight, pair, context):
  0.41 ms at 3k and 10k, 1.2–1.4 ms at 50k (wall, loaded machine; instruction counts in
  docs/perf/index-reparse.md).
- What's left in tree-sitter: a reparse still visits every sibling at each level on the
  path to the edit (each separator newline is re-lexed: its lex mode depends on the external
  scanner). That's about 1 µs per top-level form: 0.8 ms on the generated 50k file (910
  modules), 5–15 ms on the 200k file (3,600 modules). Real files have few top-level forms.
  This is in the upstream report too.
- The unpatched grammar is still reachable as `tree_sitter_elixir::LANGUAGE` for
  comparison tools. `dump_tree` now prints the patched tree, which is what ide-index sees.
- Revisit when tree-sitter-elixir releases reserved words or another fix for the phantom
  version, or when the bundled grammar moves to ABI 15.

## Sources
tree-sitter 0.27.3 `lib/src/parser.c` (`ts_parser__reduce`, `ts_parser__reuse_node`,
`ts_parser__lex`), `lib/src/language.c` (reserved words), `lib/src/subtree.c` (fragility),
MIT. tree-sitter-elixir 0.3.5 `grammar.js`, `src/tree_sitter/parser.h`, `src/scanner.c`,
Apache-2.0. Read for the analysis; no code copied. The layout structs mirror the public
`parser.h` ABI.
