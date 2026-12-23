# 1046 — Packages rows show their actions on hover, so the requirement and the lock are not cut

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch F, under spec §13.0 · **Tickets:** hardening F, U-01, C-08 · **Related:** ADR 1045 (tooltips)

## Context
Each row in Packages showed the name, the requirement and the lock ("phoenix ~> 1.8.1 ·
locked 1.8.19"), then three always-visible icon buttons: Open Source, Docs and Remove.
In the 300 px sidebar the buttons took about 70 px. Most rows were cut to "phoenix
~> 1.8.1 · locked 1…" or "phoenix_live_view ~> 1.1 · l…", so the version, which the row
is for, was the part that was lost.

Conventions:
- **VS Code:** row actions in Source Control, the Extensions list and Test Explorer
  appear on hover or selection, drawn over the end of the row.
- **IntelliJ:** the Dependencies tool window shows the version in the row. Actions are in
  the context menu and the toolbar.
- **Xcode:** the Package Dependencies list shows name and version. Actions are in the
  context menu.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. The three buttons appear on hover, over the end of the row on an opaque background. The detail gets the full width and has a tooltip with the full text. The context menu (right click) keeps all four actions** | versions readable at a glance; actions one hover away, as in VS Code | the actions are not visible until hover (the context menu and the package page have them too) |
| B. Two-line rows (name; requirement and lock) | everything visible | twice the height for a list that is usually short anyway; harder to scan |
| C. Drop the requirement and show only the lock | short rows | the requirement is what `mix.exs` says, needed when the lock is newer |

## Decision
A. Row ids and actions are unchanged (`hex-src`, `hex-docs`, `hex-remove`, the context
menu). A very long row still ends in an ellipsis, with the full detail in its tooltip.

## How to overrule
Remove the `absolute`/`invisible` wrapper around the three buttons in `PackagesPanel`'s
installed rows.
