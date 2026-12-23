# 0676 — `=`, `o` and `O` use a small Elixir block-structure indenter

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0672, 0673

## Context
`=` must reindent, and `o`/`O` must open a line at the right indent. In insert mode the
editor's own Enter indents; `o`/`O` are engine edits and need an indent of their own.
There is no Elixir formatter in-process (mix format is a separate process, ADR 0362).

## Decision
`vim/indent.rs`: `do`, `fn`, a clause head (`… ->`) and an unclosed bracket open a level;
`end` and closing brackets close one; `else`/`rescue`/`catch`/`after` line up with their
`do`; the next clause head lines up with the previous one. It starts from the nearest
line at column 0 above, so `==` on one line costs a few lines of work. Other languages
keep the previous line's indent. `shiftwidth` is 2.

## Alternatives considered
- **`mix format` for `=`.** Rejected: a process per operator, trusted folders only, and it
  reformats more than the lines asked for.
- **Tree-sitter indent queries.** No query file exists for the Elixir grammar we ship.

## Consequences
- `=ae` reindents a function; heredoc contents are left alone.
