# 0698 — The failure panel labels assertion values "left" and "right", as ExUnit does

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADR 0273 (partly superseded: the labels only)

## Context
ADR 0273's panel labelled the assertion's left value "Expected (left)" and the right
value "Actual (right)". Elixir's convention, which `mix new`'s generated test and
ExUnit's docs follow, is `assert actual == expected`: the actual value is on the
**left**. The learning project's tests follow that convention. The old labels told a
beginner that the wrong side was expected.

## Decision
The labels are **left** and **right**, ExUnit's own words, which say nothing about which
side is expected. The highlighting is unchanged. The Windows demo README is updated.

## Alternatives considered
- **Guess which side is the literal** and call it "expected". Rejected: a guess, and
  wrong for `assert compute() == other_compute()`.
- **Swap the labels** to "Actual (left)". Rejected: plenty of tests are written the
  other way round.
