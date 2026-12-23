# 0803 — Frame classification for runs and pasted text without the test catalog

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0792, D-03

## Context
D-03 builds its `FrameContext` from the test catalog. The console and the RUN dock know
the run's directory and, for the console, its application name; pasted text knows the open
folder at most.

## Decision
- `readable::model::classifier_for(root, app)`: the run's application at the root, every
  `apps/*/mix.exs` of an umbrella, the folder name when nothing else is known, and
  `deps/` as the dependency directory. Pasted and terminal text use the open folder.
- Applications not in the project are dependencies unless they are Elixir's or OTP's.

## Alternatives considered
- **Wait for the workspace index's app list.** Rejected: the console starts before it, and
  the fallback is right for single-app projects, the common case.

## Why
Cheap, synchronous, and right for the fixture projects; umbrellas covered by `apps/*`.
