# 0674 — Registers: Vim's set, with the unnamed register on the system clipboard (unnamedplus)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADR 0673

## Context
V-01 lists the unnamed register, `"a`–`"z` and `"+`. A Neovim user with LazyVim expects
`y` to reach the system clipboard.

## Decision
1. `register.rs` implements the unnamed register, `0` (last yank), `1`–`9` (deletes of a
   line or more, shifted), `-` (small deletes), `a`–`z` (`A`–`Z` append), `_`, `+` and
   `*`, and the read-only `.` `/` `:`; each value is charwise, linewise or blockwise.
2. With `unnamedplus` a yank or delete also emits `Effect::Clipboard(text)`; a put reads
   `Ctx::clipboard` and uses the engine's copy (with its kind) when the clipboard still
   holds the same text, else the clipboard as charwise text (linewise when it ends with a
   line break).
3. `"+` and `"*` are the same clipboard (no X primary selection).

## Alternatives considered
- **No clipboard integration** (Vim's default). Rejected (ADR 0673).
- **Store the kind in the clipboard's metadata.** GPUI's `ClipboardItem` can carry it,
  but other apps drop it; comparing the text is enough.

## Consequences
- `:reg` lists the registers. Macros (`q`) record into the same registers.
