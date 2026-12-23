# 1024 — The welcome sheet asks about Vim keys first, so the choice is visible at 1280×720

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch E, under spec §13.0 · **Tickets:** V-01, N-01, hardening E · **Related:** ADRs 0711, the welcome sheet (What's New)

## Context
At 1280×720 the welcome sheet's "Use Vim keys?" row was below the fold, after What's New
and New to Elixir (`he-welcome-720-before.png`). A Neovim user's first decision is
whether the editor speaks Vim. If the row is hidden, they press `i` and `:w` in a
non-modal editor first.

Conventions:
- **Zed:** the first welcome page has a "Vim mode" checkbox near the top, next to the
  base keymap choice.
- **VS Code:** the *Get Started* walkthrough offers keymaps early. The Vim extension is
  a separate install.
- **IntelliJ:** offers IdeaVim in the first-run plugin picker.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Move the Vim row right after the title** | visible at 1280×720 and above; one row of height | What's New starts one row lower |
| B. Make the sheet scroll to it | no reorder | hidden until scrolled; easy to miss |
| C. A separate first-run question | louder | a new flow in the hardening window |

## Decision
A. `he-welcome-720-after.png`.

## How to overrule
Move `vim_row` back after New to Elixir in `whats_new.rs`.
