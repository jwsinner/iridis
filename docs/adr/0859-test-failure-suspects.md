# 0859 — Test failures: below the test, and "Use Actual Value as Expected"

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0856, 0863

## Decision
- **Go to Suspect from a test** goes to the first project frame below the test (the code
  under test), certain; with none, the assertion's line, certain.
- **"Use Actual Value as Expected"** for a failed `assert left == right` whose right side
  and left value are literals (numbers, strings, atoms, lists, tuples, maps and structs of
  those): the right side's text on the assertion's line (or the five after it, for a
  wrapped assertion) is replaced by the left value on one line. **Likely**, "the
  expectation becomes what the code returned; check the diff first": it is right only if
  the code is. The preview shows the diff before anything changes (ADR 0863).
- From TEST RESULTS the structured failure is used (the assertion's code, left and right;
  the exception's module and message; ExUnit's formatted block, which keeps the blame's
  marks, ADR 0857); from output text, the ExUnit block.
