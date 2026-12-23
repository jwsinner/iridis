# 0684 — Vim mode costs nothing when off and next to nothing when typing in insert mode; paired `edit.input` runs measure it

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0153, 0671

## Context
V-01 acceptance: "`edit.input` is unchanged in paired runs with Vim on and off." Spec
priority: perf first.

## Decision
1. Vim off: no interceptor, no observers, nothing per keystroke but a `None` check in
   `on_edits` and the caret observer.
2. Vim on, insert mode: the interceptor checks focus and the completion menu, converts the
   keystroke, and `Vim::passthrough` checks the mode, the queue, Esc, the Ctrl set and the
   insert mappings (none by default) before letting the key go on.
3. `perf_edit` gains `IRIDIS_PERF_EDIT_VIM=1`: Vim on, `End` then `a`, then the usual 200
   keystrokes; the JSON says `"vim": true`. Paired runs on the same machine compare it with
   a normal run (numbers in docs/progress.md's V-01 entry).
4. Normal-mode commands clone the rope (O(1), ropey) per key and slice only what they read.

## Alternatives considered
- **A separate `edit.input.vim` budget.** Not needed if the numbers match; no change to
  `perf/budgets.toml` proposed.

## Consequences
- A regression in the passthrough path shows up as a gap between the paired runs.
