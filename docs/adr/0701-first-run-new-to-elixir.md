# 0701 — The first-run sheet gets a "New to Elixir?" section; the edition is not bumped

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADR 0634 (first-run sheet)

## Context
"The first-run sheet points at the macro viewer, IEx with Evaluate Selection (C-20), and
the runtime view." V-01 may change the same sheet, so the change must be small and
additive.

## Decision
- **The section.** `crate::learn_ui::first_run::Learning` reads the keys once when the
  sheet opens, like the rest of the sheet. It renders four rows below "What's New":
  - Learn Elixir in Iridis (New Project)
  - See what a macro writes (the macro viewer)
  - Try a line in IEx (Evaluate Selection)
  - Watch processes run (Show Runtime)

  Each row shows its key chip, or the palette command when the action has no key.
- **The hook in `whats_new.rs`** is two lines: read the keys, and add the section as a
  child.
- **`EDITION` stays "alpha-1".** The alpha has not shipped, so nobody has seen the
  sheet yet. The lead bumps it at release if V-01's changes need it.

## Alternatives considered
- **A separate first-run sheet for beginners.** Rejected: two sheets at startup is one
  too many.
- **Asking "are you new to Elixir?" first.** Rejected: it is a question in the way. The
  section is skippable at a glance.
