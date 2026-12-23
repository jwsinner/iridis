# 0879 — Function extents ignore annotation columns

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0523, 0870

## Context
`iridis_dbg_table:max_line/2` computes a function's last source line by walking its forms.
It walked into each node's annotation too, so an Elixir `{Line, Column}` annotation's
column counted as a line: harmless while columns are smaller than the line numbers, but a
long line near the top of a file (column 60 on line 12) could stretch a function's extent
past its end, and a breakpoint between functions could then resolve into the wrong one.
The same walk in the new line pass showed it (a spurious line 16 in the lab).

## Decision
Skip the annotation element when walking (the node's second element); nothing else
changes.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Skip annotations (chosen)** | Slightly less work | Extents are lines | — | — |
| B. Leave it | — | Rare wrong resolution near short functions with long lines | — | — |

## Consequences
- No test listed the wrong extents; all gated suites pass with the fix.

## How to overrule
Revert the `max_line/2` change.
