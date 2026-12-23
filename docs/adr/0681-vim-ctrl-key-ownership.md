# 0681 — Ctrl keys: Vim takes only the ones it gives a meaning; the rest stay the IDE's

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0671, 0678

## Context
Vim and the IDE both want Ctrl chords. A Neovim user expects `Ctrl-d`/`Ctrl-u`, `Ctrl-r`,
`Ctrl-v`, `Ctrl-o`/`Ctrl-i`, `Ctrl-w` and `Ctrl-a`/`Ctrl-x`; an IDE user expects Ctrl+S,
Ctrl+P and the palette. On macOS the IDE's chords are Cmd and never collide.

## Decision
- Normal and visual mode take `Ctrl-` `d u f b e y r v o i a x w g [`; `Ctrl-[` is Esc.
- Insert mode takes `Ctrl-` `o r w u t d n p h [`.
- Every other Ctrl chord, every Cmd and Alt chord (Alt+Enter: Apply Suggested Fix) and
  the F-keys go to the IDE.
- A user mapping for a key takes it in its mode.
- Ctrl-C stays copy (not Esc).

## Alternatives considered
- **Vim takes every Ctrl key** (IdeaVim's "handler" choice per key). Rejected for the
  alpha: Ctrl+S and Ctrl+P must keep working without configuration.

## Consequences
- `Ctrl-q` (block visual in Windows Vim) is not taken; `Ctrl-v` is.
- `<C-w>` window commands map to tab commands until splits exist.
