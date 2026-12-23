# 0682 — The mode is a badge at the status bar's left; the command line is a strip under the editor

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0680, 0453

## Context
V-01: a status-bar badge shows the mode; a small `:` command line with completion. The
status bar is its own entity (ADR 0453's layout), so cursor moves re-render only it.

## Decision
1. **Badge**: the first status item, a pill tinted by mode (normal: accent, insert:
   success, visual: warning, replace: danger, command/search: info), then the keys of an
   unfinished command (`2d`, `"a`) and `recording @q`. Hidden with Vim off.
2. **Command line**: a strip under the editor area in the code font, `:`/`/`/`?` and the
   text with a caret; Tab completions wrap above it, the selected one highlighted.
3. The editor emits `EditorsEvent::VimStatus` only when the status changes.

## Alternatives considered
- **The command line in the status bar** (as Vim does). Rejected: the status bar is small
  text and full of items; a strip reads better.
- **A floating command palette** (noice.nvim style). More code, no gain for the alpha.

## Consequences
- Messages (`E486: Pattern not found`, `3 substitutions`) use the status notice.
