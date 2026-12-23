# 0853 — A lexical block scanner instead of a parser

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0854, 0857

## Context
A missing `end`, an extra `end` and an unclosed bracket happen in code that does not
parse. The clause heads of a `FunctionClauseError`, a `case`'s clauses and a `with`
must be found in the same files. The workspace index (C-02) indexes symbols, not blocks.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Elixir's own tokenizer through a VM (`Code.string_to_quoted` with columns) | a VM call per analysis | exact on code that parses | — | needs a running VM; fails on exactly the broken files that matter; G9 |
| B. tree-sitter-elixir (already in the app for highlighting) | fast | error recovery makes guesses we cannot label | — | its error nodes do not say which `do` lost its `end` |
| C. A lexical scan: skip what can hide a keyword, pair `do`/`fn` with `end` and brackets, keep each line's indentation | microseconds per file | works on broken code; every decision explainable | — | not a parser (documented limits) |

## Decision
C (`ide_suspect::scan`). It skips strings, heredocs, charlists, sigils (all delimiters),
comments, `?c` literals, quoted atoms, `do:` keys, `:do`/`:end` atoms and `.end`
fields, and pairs the rest the way the tokenizer does. `split_args` splits a call's
arguments at top-level commas.

## Consequences
- Everything built on it is labelled likely when it relies on structure (ADR 0854).
- Unit tests cover strings, atoms, keywords, sigils and a module left open.
