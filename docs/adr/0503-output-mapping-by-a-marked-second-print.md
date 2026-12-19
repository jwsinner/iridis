# 0503 — Output ranges and hygiene from a marked second print, aligned on the host

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18 agent · **Tickets:** C-18

## Context
The expansion is shown as formatted Elixir. To highlight what an unquote produced, or to
colour a hygienic variable, we need byte ranges in that text. `Macro.to_string/1` and
`Code.quoted_to_algebra/2` do not report where each node ended up, and the formatter
re-lays out freely (parens, line breaks, keyword brackets), so positions cannot be
computed from the AST.

## Decision
- The VM prints the final AST twice with `Code.quoted_to_algebra/2` (the project's
  `locals_without_parens` from `Mix.Tasks.Format.formatter_for_file`, cached): a clean text
  F, and a marked text M in which each tracked node is wrapped as `__ir__(id, node)` (or
  `__ih__(id, call)` for a function name in a head). M is parsed again with
  `token_metadata` and `columns`, which gives each marker's open position and its closing
  paren.
- The host aligns M to F character by character, skipping whitespace in both, the markers'
  own text in M, and brackets/parentheses that only one side has (a wrapped keyword list
  loses its brackets; `use(...)` gains parentheses inside a marker, also at the very end of
  the text). A marker's range in F runs from the first character matched after its open to
  the last matched before its close. If the texts stop agreeing anywhere, the markers after
  that point are dropped: a fragment without a highlight, never a wrong one (unit tests in
  `crates/ide-runtime/src/macros/map.rs`).
- Elixir columns count characters; the host converts with a line index over the text.
- **What is marked** (`annotations`):
  - `{:unquote, id}`: a node tagged by ADR 0502;
  - `{:var, name, context, counter}`: a variable; `context` is the module whose quote made
    it (a hygienic variable the caller cannot see) or `nil` for a caller variable, and
    `counter` tells apart two variables of the same name (not marked: definition heads'
    names, anything under `@`, the right of `::`, `&name/arity`);
  - `{:var_bang, name}`: `var!(name)`, the macro reaching into the caller;
  - `{:alias, written, resolved}`: an alias as written and the module it resolved to.
- Top-level blocks print as separate statements (a `use` expanding to a one-element block
  does not print with parentheses); untagged nested blocks are spliced. The text is capped
  at 512 KiB and the markers at 4,000.

## Consequences
- Two prints cost ~2–5 ms for the fixtures' expansions (`format_us`), well inside the
  budget.
- The panel frames unquoted fragments, colours hygiene with a legend (macro variable,
  caller variable, `var!`) and says on hover what a fragment is ("prefix: a variable of the
  macro (Ecto.Schema, counter N); hygiene hides it from the caller", "Repo is Shop.Repo").
