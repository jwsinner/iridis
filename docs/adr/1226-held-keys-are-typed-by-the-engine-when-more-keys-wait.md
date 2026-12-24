# 1226 — The engine types a held key itself when more keys wait in the run

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (found by the honest simulator, ADR 1220) · **Related:** ADRs 0670, 1134

## Context
In insert mode the engine hands typed keys back to the editor (`Effect::Native`), which types
them with `window.defer`, after the run. A key a mapping held (`inoremap jk <Esc>` holding
`j`) is flushed when the next key doesn't complete the mapping. When that next key is an
arrow, the arrow moves in the same run, and the editor types `j` after it, at the new place:
`k2::mapping_counts_noremap_and_held_keys` gave `j¦xab` for `a¦xjb` once the simulator
typed handed-back keys when the app does.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The engine types the key when its queue isn't empty** | an engine edit for a flushed key only | the key lands where it was typed | the editor's typing (and its input-method handling) is kept for ordinary keys | — |
| B. Type every insert-mode key in the engine | — | — | loses the editor's typing behaviour (auto-pairs, IME) | — |
| C. Defer the arrow too | — | every motion one frame later | — | order across mixed effects |

## Decision
**A**: `engine = replaying || !native || Replace || !queue.is_empty()`.

## Consequences
The k2 test passes in the honest simulator.
