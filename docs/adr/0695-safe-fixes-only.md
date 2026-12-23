# 0695 — "Show me" fixes only where the compiler named the right text

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0694, 0697

## Context
The ticket asks for a "show me" fix "where one is safe". A wrong automatic edit teaches
the wrong thing, so the bar is high.

## Decision
A fix exists only in three cases:
- **An undefined remote function** whose "Did you mean" lists exactly one function with
  the same arity: `.upcse` becomes `.upcase`.
- **A missing alias** where "Did you mean" names the full module: `Pipes.shout` becomes
  `Learn.Pipes.shout`.
- **An unused variable:** `x` becomes `_x`.

The fix replaces one occurrence of the name on the reported line, bounded as a whole
name. If the name occurs zero times or more than once, there is no fix, only the
explanation.

Everything else gets an explanation and, where it helps, an example of the right shape
(missing `end`, a function clause). A close map key for a KeyError (at most 2 edits,
`:nmae` to `:name`) is named in the paragraph, not applied: the map may really be
missing it.

## Alternatives considered
- **Insert a missing `end`.** Rejected: where it belongs is a guess. The compiler's hint
  line is shown instead.
- **Rewrite with Sourceror or the refactoring engine.** Rejected: a one-word swap on one
  line needs no AST, and the preview shows exactly what changes.
