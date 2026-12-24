# 1324 — A click that brings the window to the front stops a running macro

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AE, under spec §13.0 · **Tickets:** hardening AE (review of batch AB, finding 5) · **Related:** ADRs 1273, 1290

## Context
ADR 1290 stops a sliced Vim run (a long macro) at any mouse-down in the window. On macOS the
click that brings an inactive Iridis window to the front is such a mouse-down, so it stops a
macro that was running while the user was in another app. The review asked whether to keep
that.

## Research
- gpui-fast-macos 0.1.23 (`window.rs`, read): the view accepts the first mouse
  (`acceptsFirstMouse` returns YES) and marks that left mouse-down `first_mouse: true`.
- Nothing in gpui-base, gpui-kit or Iridis tests `first_mouse`: the focusing click is an
  ordinary click everywhere. In the editor it moves the caret; in a panel it acts (the file
  tree opens a file, Problems jumps).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep it: the focusing click stops the run** | none | one rule: a click stops it | the run the user left running stops when they come back by clicking | — |
| B. Let a `first_mouse` click through | none | — | the run goes on | the click still moves the caret or jumps, and the run goes on there: what ADRs 1273 and 1290 stop |

## Decision
**A**, unchanged. Coming back by Cmd+Tab or the Dock does not click, and the run goes on.

## Consequences
- Founder check (macOS): "Vim macros and Replace mode (hardening AE)" in
  `docs/demo/README-macos.md`.
