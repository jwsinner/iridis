# 0903 — Phoenix and Ecto commands in the palette; keys inside the view only

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0827, 0902

## Context
The view needs entry points, and keyboard use within it, without taking global shortcuts
that other tickets (and Vim mode) want.

## Decision
- **Palette commands** with stable ids: "Phoenix: Show Routes", "Phoenix: Check Routes
  with mix phx.routes", "Ecto: Show Schemas", "Ecto: Show Migrations", "Ecto: Refresh
  Migration Status", "Ecto: Migrate (dev)…" and "Ecto: Roll Back One Migration (dev)…".
  The last two open the same confirmation (ADR 0900). None has a default global shortcut.
- **In the view** (key context `PhoenixView`): Escape closes, Up and Down move the
  selection, Enter opens, and Cmd+F (macOS) or Ctrl+F (elsewhere) focuses the filter. The
  binding is chosen per platform at compile time because `KeyBinding::new` does not accept
  the `secondary-` modifier (a test would not catch the panic: it fires at app start).
- Elements carry roles and test ids (`.test_support()`), as elsewhere.

## Alternatives
Global shortcuts for Show Routes and friends: rejected for now. The palette and the
journey entry ("phoenix") reach them, and a shortcut can be added when the keymap work
settles.

## Consequences
- A wrong keystroke string panics only at app start, so the bindings were checked by
  running the app (the screenshot runs start it on Linux), not by unit tests.
