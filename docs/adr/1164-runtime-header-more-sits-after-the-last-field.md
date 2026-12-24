# 1164 — The Runtime header's "…" sits right after the last field shown

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (U-01 polish, from batches F and G) · **Related:** ADRs 1040, 1022

## Context
ADR 1040 drops the header's run details whole, last first, and shows "…" with the full
details in a tooltip. The "…" was a sibling after the details, which take the rest of
the row (`flex_1`). So it sat at the end of the row, next to Refresh, with a gap of up to
a field's width after the last field shown (`docs/demo/img/ho-runtime-header-before.png`:
"OTP 29" at 880 px, "…" at 957 px).

## Decision
The layout already tells whether the last field is on the first line. Now each field
(and the command) also reports its right edge when it is on the first line. The "…" is
placed inside the details, absolutely, at the furthest edge, 2 px after it. While the
details are cut they keep 20 px free at their right (`MORE_W`), so the "…" always has
room. A change of that edge redraws once, as the cut flag already did. Nothing is
measured that was not laid out anyway; the cost is one canvas per field.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Measure each field's edge, place the "…" there (chosen)** | A few closures per header layout | — | The "…" reads as part of the line | One extra frame when the edge moves |
| B. Let the details shrink to their content | — | — | The "…" still floats up to a field's width away | — |
| C. Truncate the last field with an ellipsis | — | — | Cuts a word, against rule 8 | — |

## Evidence
Before and after at 1280×720: `docs/demo/img/ho-runtime-header-{before,after}.png`
("OTP 29 …"). At 1440×900 it reads "up 12s …". Checked in both themes and both sizes.
