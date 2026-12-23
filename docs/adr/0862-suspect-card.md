# 0862 — The suspect card over the editor

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0857, 0861, 0863

## Decision
Go to Suspect opens the suspect file at its line and a card at the editor's top right
(540 px wide, at most 560 px tall, scrolling inside), focused once the file is the active
editor:

- **Header:** what failed ("Compile error", "Test failed", the exception module).
- **The message's first line**, code spans as code.
- **Where:** the `file:line` link, the confidence badge (certain green, likely amber), what
  is there ("The call to `SampleBank.Money.subtract/2`") and "Why certain/likely: …".
- **Clauses** (FunctionClauseError): the arguments, then each head with its source line,
  a check or cross per clause, the failing argument or guard highlighted in the head, or
  "could not compare every part"; the evidence's label; a note while the helper is asked
  or why it is not.
- **Value against pattern** (MatchError, CaseClauseError, a failed `==`).
- **Notes** (keys present, arities, whether the database answers).
- **Fixes:** each with its badge and origin, likely ones with why; disabled ones dimmed
  with the reason. Up/Down choose, Enter takes (an edit opens its preview), Escape closes.
- **"In plain words"** (N-01's explanation of the same error).
- **Footer:** the keys and "Nothing changes until you apply a preview."

## Alternatives considered
- **An inline popover at the line.** The suspect line can be far from where the fixes
  fit; the card at a fixed place keeps the line visible and the layout stable.
