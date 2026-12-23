# 0873 — A body that starts with a literal takes its line from the source file

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0492, 0870, 0872

## Context
Elixir literals (atoms, numbers, binaries without interpolation, lists and pairs of
literals) have no metadata, so in the forms a literal body (`0 -> :fizz` with `:fizz` on
the next line, `else :neg`) carries the line of its enclosing construct or 0. Its
`debug_line` is then the head's, and a breakpoint on the literal's own line moves away.
The debug info has no other trace of where the literal was.

## Decision
- Only when a clause's first body expression is a literal with no later line: parse the
  module's source file once (lazily, per module, files ≤ 4 MiB) with
  `Code.string_to_quoted/2` (`columns`, `token_metadata`, `literal_encoder` wrapping each
  literal in a `__block__` with its position). From that AST, index: the exact position of
  each clause's `->`, of each `def`'s name, and each `if`/`unless`'s line with its
  `do`/`else` bodies' positions.
- Match by those exact positions and by the literal's value (`same/2`); an `if` line with
  two `if`s is ambiguous and gets nothing. A source that does not match (edited since the
  build) gives nothing: the line stays the compiler's. No source, no change.
- Move only the literal's annotation. A literal cannot raise, so no stack trace changes.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Parse the source only when needed, match exact positions (chosen)** | 0.2–1 ms per file, 5–21 ms for 3,000 lines; most modules never parse | Literal bodies breakable | — | Source drift: positions do not match, nothing changes |
| B. Leave literal bodies at the head line | 0 | `else :neg` and `0 ->\n :fizz` not breakable | — | — |
| C. Recompile from source | Seconds | — | — | Needs the project's environment |

## Consequences
- `body` kind in the line table (165, 171, 177, 180, 185, 187 of the fixture).
- `receive … after` and `try … after` literal bodies are not indexed (not in the ticket's
  list; recorded in the progress entry).

## How to overrule
Make `source_line/3` return `{none, S}`.
