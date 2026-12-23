# 0854 — Where a missing `end` goes, an extra `end`, an unclosed bracket

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0853, 0855, 0864

## Context
The compiler reports where it gave up, often the `defmodule`'s `do` or the end of the
file, not the block that lost its `end` ("missing terminator: end (for "do" starting at
line 1)"). The ticket's notice says "missing `end` (likely after line 37)".

## Decision
From the scan (ADR 0853) and the indentation, the way a reader finds it:

1. The first block whose `end` sits left of its opener's line (an `end` at the
   `defmodule`'s indentation closing a `def`) lost its own `end`.
2. Its `end` belongs after the last code line before the first line whose indentation
   goes back to the opener's level or less.
3. Otherwise the innermost opener still open at the end of the file lost its `end`,
   placed the same way.

The fix "Insert `end` after line N" inserts it at the opener's indentation.

- **An extra `end`** ("unexpected reserved word: end"): the line the compiler's hint names
  ("the "end" on line 5 may not have a matching "do""), else the first `end` right of its
  opener's indentation, else an `end` with no opener. The fix is "Remove the `end` on
  line N".
- **An unclosed `(`, `[` or `{`**: the last opener never closed (of the kind the message
  names). If the next code line does not continue it (its indentation is not deeper), the
  closer goes at the end of the opener's line.
All three are **likely**; the reason says which rule.

## Consequences
- Corpus: 5 cases (def, if, module, cascade in phoenix, extra end) and a missing paren,
  all right on both versions (ADR 0864).
- Misplaced indentation (code not run through `mix format`) can mislead rule 2; the label
  says it is a guess, and the preview shows the result before anything changes.
