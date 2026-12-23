# 0796 — Repeats collapse, warnings de-duplicate across recompiles, a compile cascade groups under its first error

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0791, C-10 (recompile)

## Context
A flood often repeats one line; every recompile reprints the same warnings; one missing
`end` or a renamed function produces many errors. The ticket asks for counts with first
and last time, warnings de-duplicated across recompiles, and the first error of a cascade
marked as the likely cause with the rest grouped under it.

## Decision
- **Repeats:** a closed top-level entry identical in kind, level and text (time ignored)
  to the previous one is folded into it: `repeat` counts, `time` and `last_time` give the
  first and last time ("×12").
- **Warnings:** keyed by (file, line, column, hash of the message). A warning seen in an
  earlier compile run is hidden and counted on the newest copy, so each warning shows
  once, in the run that printed it last.
- **Cascades:** within one compile run ("Compiling N files" up to the next), the first
  error entry is marked `likely_cause` and the following errors become its `cascade`
  (hidden, "+N more", shown when the card opens). A missing `end` produces one
  TokenMissingError on Elixir 1.19/1.20, so the corpus's cascade is three undefined
  variables plus the CompileError that follows (`compile_errors.log`).

## Alternatives considered
- **Collapse non-adjacent repeats.** Rejected: reorders the story; the filter and search
  already find them.
- **Guess the cause by error kind.** Rejected: the first error in file order is what
  Elixir itself reports first and what usually causes the rest.

## Why
Simple rules, each checked against real recordings.
