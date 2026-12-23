# 0851 — A stack frame without a file may carry arguments with spaces

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0792, 0807

## Context
Logger's report of a `FunctionClauseError` prints the failing call with its arguments as
the first frame, without a file: `(shop 0.1.0) Shop.Cart.with_quantity(%{id: 1}, :two)`.
`ide-output`'s frame parser rejected a file-less frame whose text contained a space,
so the arguments, which O-02 needs for the stub clause and the helper's matcher, were
lost.

## Alternatives
- **Parse the arguments in `ide-suspect` from the raw line.** Duplicates the frame grammar.
- **Accept spaces after the first `(`** in a file-less frame, as long as the name before
  it has none. Chosen.

## Decision
`frames::parse` takes the name as the text before the first `(` and requires only that
to be space-free. The arguments stay in `function`; `clause::args_from_frame` splits
them at top-level commas.

## Consequences
- O-01's corpus and unit tests still pass. No hot crate is touched.
