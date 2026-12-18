# 0070 — Cold scanner: hand-written byte tokenizer plus a token walk

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-10b (T7)

## Context
A-10 measured tree-sitter cold indexing at ≈ 240× the warm floor (1,036 ms single thread for
the 8.66 MB Elixir stdlib), which unblocked A-10b: a purpose-built single-pass scanner that
extracts the same facts as the tree-sitter extraction (`FileSymbols`: modules, functions and
clauses with arity/defaults/guard/body flags, `@spec`/`@callback`/`@type` names, describe/test,
`~H` regions, the mix.exs `deps` literal) without a syntax tree, identical on the conformance
corpus. Hot-crate rules apply (tickets §3.4): no per-item allocation, no string-keyed maps.

The hard part is not finding `def`: it is knowing what is code. Elixir has strings, charlists,
quoted atoms and sigils with eight delimiter pairs, uppercase (raw) and multi-letter sigils,
heredocs with their own terminator rules, nested `#{}` interpolation, `?x` characters (`?"`,
`?#`), keyword keys (`do:`), and newline-sensitive call extents (`foo a, b` vs `foo\n+ b`).
Getting any of these wrong desynchronises `do`/`end` depth for the rest of the file.

## Research
- tree-sitter-elixir 0.3.5's `grammar.js` and `src/scanner.c` (the open-buffer parser) were
  read for the lexical rules the scanner must mirror: the newline-before-binary-operator list,
  heredoc closers only after a newline and indentation, `\` + closing delimiter in raw sigils,
  sigil names `[a-z]` (interpolating) and `[A-Z][A-Z0-9]*` (raw), modifiers `[a-zA-Z0-9]*`, no
  delimiter nesting inside sigils, keyword keys `/:\s/`, aliases `Foo . Bar` with whitespace,
  operator atoms, `not in`, the `foo -1` call rule, and the operator precedence table.
- `extract.rs` (A-10) defines what is recorded where (module/describe/test/def-body/quote
  frames, which calls are descended); the scanner reproduces it rule by rule.
- Measured on the stdlib: tokenizer alone 13.9 ms (623 MB/s, 11.7 ns per token, 1.19 M tokens);
  full scan 22.9 ms (378 MB/s) vs 1,082 ms for tree-sitter parse + extract (47×). Instruction
  counts: 3.6 M for the generated 73 KB file vs 6.9 M for tree-sitter's extraction alone on an
  already-parsed tree.
- Hot spots found with `perf` and fixed: a two-level dispatch (class table, then a match per
  punctuation byte) cost indirect-branch misses → whitespace handled inline before a single
  dispatch; identifier and alias runs scanned eight bytes at a time (SWAR, exhaustively tested
  against a byte loop); a first-byte × length filter skips the keyword match for ~95% of
  identifiers; the walk skips uninteresting tokens in a tight loop. Tried and rejected after
  measuring: deferred line/column resolution with a sort (slower), a SWAR line table (slower
  than `memchr_iter`), forced inlining (no gain).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Hand-written tokenizer (flat token array with opener→closer links) + token walk with a small precedence parser for heads** | ~380 MB/s per core; zero allocation per file; groups skipped in O(1) via links | ~2.5k lines; every rule cites the grammar; differential + generated tests | — | Must track tree-sitter-elixir's lexical rules when the grammar is upgraded |
| B. Byte heuristics (regex/memmem for `def`, indentation for nesting) | Fastest | Small | — | Wrong on strings, heredocs, sigils, `do:` forms: fails "identical on the corpus" |
| C. Full recursive-descent Elixir parser building an AST | Slower than A (allocates nodes), faster than tree-sitter | Large; duplicates tree-sitter's job | — | Two full parsers to keep in sync |
| D. Lexer generator crate (`logos`) + walk | Similar to A for simple tokens | Less code for simple tokens | — | Sigils, heredocs, interpolation and the newline rules are context-sensitive: they need hand-written callbacks anyway; new dependency in a hot crate |
| E. tree-sitter lexer only (no parse) | No public API for lexing without parsing | — | — | Not available |

## Decision
Option A. `scan/lex.rs` produces 16-byte tokens (start, end, link, kind, sub, flags) into a
reused `Vec`; comments and whitespace are not tokens but `SP`/`NL` flags on the next token;
literals without interpolation are one token, interpolated ones an open token, the inner code
as ordinary tokens and a close token; every opener (`(`, `[`, `{`, `<<`, `do`, `fn`, `#{`,
interpolated literal) links to its closer. `scan/mod.rs` walks the tokens with A-10's frame
rules and analyses definition heads with a precedence-climbing parser over token ranges
(`when`, `\\`, operators-as-names, `unquote`, heads without parentheses).

## Reasoning
Performance: one pass, no tree, no allocation in steady state; the links make "skip this
group" constant time, which is what keeps the walk at ~9 ms for 1.2 M tokens. DevX: the
scanner reuses `FileSymbols` and the whole downstream table code unchanged; its correctness is
pinned by three independent checks (corpus differential, 5,000 generated programs, 77 lexical
edge cases), so a tokenizer change that desynchronises depth fails tests immediately. No new
dependency (only `memchr`, already used). Option B cannot meet the acceptance criterion; C
and D add code or dependencies without a speed advantage over A.

## Consequences
`ide_index::Scanner` is public (`scan`, `scan_into`); `index_workspace` uses it by default
(ADR 0071). A tree-sitter-elixir upgrade must re-run `tests/scan_diff.rs` on the corpus and
`tests/scan_props.rs`; a grammar change in lexical rules needs the same change in `lex.rs`.
The remaining gap to the floor is tokenizer CPU; SIMD classification of structural bytes is
the next step if `index.cold` needs it (docs/perf/a-10b-scanner.md).

## How to overrule
Set `IndexOptions { engine: IndexEngine::TreeSitter, .. }` (or change the default) to go back
to the A-10 path; nothing else depends on the scanner. Removing it means deleting `src/scan/`
and its tests.
