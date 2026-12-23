# 0805 — The terminal keeps links only; Open Last Error and Paste open a readable view in the editor area

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0413, ADR 0410

## Context
A terminal is the user's own shell; restructuring it would break programs that draw on
the screen. The ticket gives it `file:line` links only, plus "Open last error in readable
view".

## Decision
- **Open Last Error in Readable View** (palette): with TERMINAL shown, the active
  terminal's whole text (`Emu::all_text`, history and screen, the selection untouched; an
  additive method in hot `ide-term`) is recognised on a worker and opened in the editor
  area, scrolled to the newest error, opened. Otherwise it reveals the console's newest
  error.
- **Paste as Readable Output** (palette): the clipboard's text, the same way.
- The editor-area view has a header with its title and Close.

## Alternatives considered
- **Recognise the terminal continuously.** Rejected: cursor movement and redraws make the
  screen a poor log, and it costs a hot path.

## Why
Useful on demand, free when not used.
