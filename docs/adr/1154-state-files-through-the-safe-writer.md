# 1154 — Session and pin files are written through the safe writer

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (VSC-15) · **Related:** ADRs 0323, 1070–1079

## Context
VSC-15: two windows, or a save racing a quit, wrote the session file at once. `ide-fs`'s
`session::write_atomic` used one fixed temp name, so two writers renamed each other's
half-written file into place. On main, 445 of 800 concurrent saves failed or left a
truncated file. The supervision graph's pin file had the same pattern.

## Decision
Both go through `ide_write::write`: unique temp names (`iridis-session`, `iridis-pins`
tags), `fsync`, rename, and a symlinked file kept as a link. The window's place (ADR 1157)
uses the `iridis-session` tag too. The temp sweep (ADR 1151) knows these tags.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The one safe writer** | Same cost | One code path for every write | — | — |
| B. A lock file around the old writer | An extra file and a stale-lock problem | — | — | Stale locks after a crash |

## Consequences
- **Test:** `ide-fs/src/session.rs::tests::concurrent_saves_each_land_whole`. Every one of
  800 concurrent saves lands whole.
