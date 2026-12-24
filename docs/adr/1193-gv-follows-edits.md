# 1193 — `gv` after an edit reselects where the text moved

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review finding 13) · **Related:** ADR 1190

## Context
The engine saves the last visual selection's anchor and head as byte offsets for `gv`
(`:help gv`). Marks move with edits (`observed_edit`), but the saved selection did not. After
an edit above it, or one that shortened the text, `gv` selected bytes that were inside a
character or past the end; on main it panicked ("byte index is not on a char boundary").

## Decision
`observed_edit` moves the saved visual anchor and head as it moves marks: after the edit by
its length change, inside a deleted range to the edit's start. `adopt` snaps them to
cluster boundaries when the selection is shown (ADR 1190).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Move them in `observed_edit`, as marks** | Two additions per edit | `gv` selects the same text | — | — |
| B. Save line and column instead | — | Wrong after edits on the same line | — | — |
| C. Clamp at `gv` | — | Selects other text silently | — | — |

## Tests
`vim::tests::hr::gv_after_an_edit_follows_the_text` (main: panicked).
