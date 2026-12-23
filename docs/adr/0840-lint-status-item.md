# 0840 — A status-bar item for running and failed Credo and Dialyzer runs

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0401, 0833, 0839

## Context
A first Dialyzer run takes minutes, so PLT progress must be visible while Problems is not
shown. Credo's save runs are frequent and short; a permanent item would flicker on every
save.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Progress only in Problems | — | invisible when the panel is closed | — | — |
| B. A status item while a run lasts (Dialyzer's progress wins over Credo), kept after a failure as a warning, hidden after a success | one string compare per tick | visible from anywhere; a click opens Problems | the warm-up item's look and tones (ADR 0401) | a short flash on each Credo save run |
| C. A notification toast per run | — | noisy | — | — |

## Decision
B. `StatusBar::set_lint` with the warm-up's `WarmTone` (busy, done, warning). The texts are
"Dialyzer: Building PLT 2 of 3 · Elixir · 271 modules", "Credo: checking the saved file…"
and "Credo failed: …". A successful run hides the item, since the Problems counts in the
status bar already change.
