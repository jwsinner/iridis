# 1006 — Two of F-03a's open items stay open for the alpha: the fetch panel's Undo after a crash, and Format Document with an uncompiled formatter plugin

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch D, under spec §13.0 · **Tickets:** F-03a, C-13, C-06 · **Related:** ADRs 0312, 0313, 0402 (the fetch transaction and panel), 0360 (formatting route), 0711 (the hardening window: no new features), 1003–1005 (the three F-03a items fixed)

## Context
F-03a left five open items. Batch D was asked to fix those that are contained bugs and
to report the others with reasons. Three are fixed:

- Generate LiveView Resource needed a field before Preview (ADR 1003).
- Go to File listed the old path after a refactoring's Undo (ADR 1004).
- The generators' scratch copy kept secret files (ADR 1005).

The two below are not contained bugs.

### 1. The fetch panel's "Undo the change" offer does not survive an IDE crash mid-fetch
After a crash, `mix.exs` is whole (one atomic write) and keeps the new dependency,
unfetched. `mix.lock` is untouched. The crash case `mid-fetch` checks exactly this. The
offer lives in memory, with the transaction's snapshot (ADR 0312).

To keep it across a crash, the IDE would need:
- a journal on disk: the snapshot of `mix.exs`, its stamp and the plan, written before
  the edit;
- a new restart flow: find the journal, check that `mix.exs` still holds what the
  transaction wrote, then offer Restore in a new place, since the package view and fetch
  panel are closed after a restart;
- crash-consistency rules for the journal itself.

That is a new feature with its own design (where the offer appears, when the journal
expires, several projects), not a fix. The hardening window does not take new features
(ADR 0711). The state a crash leaves is valid and visible: `git diff` shows the
`mix.exs` change, Mix: Get Dependencies completes the fetch, and Undo in the editor or
`git checkout mix.exs` reverts it.

### 2. Format Document with a formatter plugin and no `_build`
A project whose `.formatter.exs` names a plugin (Phoenix's
`Phoenix.LiveView.HTMLFormatter`) and has no `_build` yet cannot be formatted until the
plugin is compiled. Expert formats once its engine has built the project. Until then,
the `mix format` fallback says "Formatter plugin … not compiled: run Mix: Compile
(formatting never compiles)". That is by design (ADR 0360): Format Document must never
start a build. A build on a big project takes minutes, would contend with Expert's own
build of the same `_build`, and is not what a keystroke should do. The message names
the fix. Making the fallback compile is a design change that ADR 0360 rejected, not a
bug.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Leave both open for the alpha, listed in the known limitations with their workarounds** | the workarounds are one command each | none |
| B. Build the fetch journal now | the offer survives a crash | a new feature in the hardening window; new crash paths |
| C. Let the fallback compile the plugin | the first format works early | a multi-minute build behind Format Document, contending with Expert (ADR 0360) |

## Decision
A. Both remain in `docs/progress.md`'s open list and in the known limitations.

## How to overrule
Ticket the fetch journal (C-13 follow-up) or revisit ADR 0360 after the alpha.
