# 1125 — The commit box clears only the message that was committed

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (ZED-33) · **Related:** ADR 0814

## Context
Zed users saw an old commit message come back in the box after committing (ZED-33,
restored from `COMMIT_EDITMSG`). Iridis never reads `COMMIT_EDITMSG`, so that part does
not apply. The audit found a nearby fault: the box was cleared when the commit finished,
whatever it held then. A message typed for the *next* commit while a slow hook or signing
ran was wiped.

## Decision
`CommitBox::committed(message)` clears the box only if it still holds exactly the message
that was committed. Amend is reset either way. A failed commit leaves the box as it is.
Nothing is restored from `.git/COMMIT_EDITMSG`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Clear only the committed text** | Free | No lost draft | — | None found |
| B. Lock the box while committing | Free | Can't type during a 30 s hook | Disabled field | — |
| C. Restore from `COMMIT_EDITMSG` as git's editor flow does | A read | The stale-message bug Zed had | — | — |

## Tests
The crash case `mid-commit`: the message is kept after the locked (failed) commit, and the
box is empty after the commit that succeeds.
