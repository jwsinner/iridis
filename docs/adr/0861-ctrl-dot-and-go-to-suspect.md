# 0861 — Ctrl+. lists quick fixes first; Go to Suspect is F4 and a button everywhere

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0547 (Refactor This), 0852, 0860, 0862

## Context
Ctrl/Cmd+. was C-19's "Refactor This". O-02 says it lists quick fixes first, then
refactors, with Expert's quick fixes too. Go to Suspect must work from an O-01 entry, a
crash card, a failed-recompile notice, a test failure and a Problems row.

## Decision
- **Ctrl+.** keeps its command (palette "Refactor This…", aliases now include "quick fix")
  and its picker. On open it copies the cursor's line and diagnostics and asks Expert for
  code actions (the buffer's edits flushed first), then on a worker: the refactorings that
  apply (C-19) and the quick fixes for each diagnostic on the line: `ide-suspect`'s,
  N-01's one-line fixes, the tool's own (Credo, Dialyzer). Expert's answer is awaited up to
  350 ms; after that the list shows without it.
- **Order:** quick fixes (✓, enabled first; certain before likely as `ide-suspect` ranks
  them; Expert's quickfixes after Iridis's; duplicates merged), then the refactorings
  (those that do not apply disabled with why), then Expert's other actions (extract,
  …). Each row's detail says how sure and who: "certain · compiler", "likely · Iridis —
  why". Taking an edit opens its preview (ADR 0863).
- **Go to Suspect** (palette, **F4**, free in every shipped keymap): the cursor's error;
  else the panel shown (TEST RESULTS' failure, the RUN dock's output, the TERMINAL's last
  error); else the last failed recompile; else an IEx run's terminal or CONSOLE's last
  error; else TEST RESULTS; else any diagnostic on the cursor's line. Buttons and links:
  every error, crash, failed test and compiler diagnostic row of readable output (CONSOLE,
  RUN dock, readable tabs), TEST RESULTS' action row, the Problems detail pane, the
  failed-recompile notice.
- **Neovim users:** `<leader>ca` maps to Refactor This (quick fixes) as before; F4 has no
  Vim-mode conflict.

## Alternatives considered
- **A separate "Quick Fix" key (Alt+Enter).** Alt+Enter is C-22's Apply Suggested Fix
  (the first fix, no list). Keeping Ctrl+. as the one list matches VS Code and Zed.
