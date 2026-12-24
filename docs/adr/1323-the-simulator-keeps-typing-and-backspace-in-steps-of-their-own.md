# 1323 — The Vim simulator keeps typing and Backspace in undo steps of their own

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AE, under spec §13.0 · **Tickets:** hardening AE · **Related:** ADRs 1194, 1220, 1292

## Context
The Vim test simulator coalesced the editor's Backspace into the typing step before it. A
step that types a flag and takes it back (`S🇫🇷<BS>`) then changed nothing; a collapse's undo
of it changed nothing, and the collapse took that for "no step left" (ADR 1292), failed, and
redid one step too few: the simulator lost the text typed after it. The random-keys test
found it once its key list grew (`<C-v>`, `R🇫🇷<BS>`, a commit of 🇺, `ae\u{301}<Esc>`; main's
engine does the same in the simulator).

## Research
gpui-base 1.0 (`input/base/undo_manager.rs`, read): an undo step has an intent (`Typing`,
`Backspace`, `DeleteForward`, `Atomic`); a batch coalesces only into a step of the same
intent. Typing then Backspace are two steps, each changing the text, so the app has no such
step.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The simulator's typing step coalesces only with its own kind (typing, or Backspace)** | none | the simulator's undo stack is the editor's | — | — |
| B. Drop a coalesced step that changes nothing | none | — | — | not what gpui-base does |
| C. Leave it and skip such key lists | — | a lost-text path the app does not have stays in the fuzz | — | — |

## Decision
**A** (`Sim::type_text_native`, `Sim::backspacing`).

## Consequences
- The random-keys test passes with the new keys; no engine change for this.
