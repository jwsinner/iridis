# 1167 — Generate's array-items hint wraps under Add Field

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (U-01 polish, from batches F and G) · **Related:** ADR 0516

## Context
The Fields section of Generate put "Array items: string, integer, boolean, decimal,
float, …" beside Add Field, truncated. At 1440×900 it was cut after "floa…", so the list
of types it exists to give was incomplete (`docs/demo/img/ho-generate-hint-before.png`).

## Decision
The hint is its own caption line under Add Field, aligned with the fields, and wraps. It
is built once (`LazyLock`), not on every render (design rule 7).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Its own wrapping line (chosen)** | Built once | Every type is readable | One more line in a scrolling form | — |
| B. A tooltip on the type field | — | Hidden until hovered | Cleaner | Not discoverable |
| C. Shorten the list | — | Incomplete | — | — |

## Evidence
`docs/demo/img/ho-generate-hint-{before,after}.png` (1440×900, light). Checked in both
themes and both sizes.
