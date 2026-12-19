# 0575 — Variable history, macro variables and generated frames

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05 · **Related:** ADRs 0492, 0524

## Context
Elixir rebinding shows as `x@1`, `x@2`, ...; hygienic macro variables become `_N` like
compiler temporaries, so DBG-02 hid them; functions defined by macros (`use
Phoenix.Controller`'s `action/2`) look like user code.

## Decision
- **History.** For a rebound name the frame lists the current value and the earlier
  versions' previews, newest first (at most 8), as `history`; `rebound` counts them.
- **Macro variables.** When the engine recompiles a module from its Elixir debug chunk, it
  marks every hygienic variable occurrence (context set) with a sentinel column, translates
  with `elixir_erl:debug_info/4`, finds the sentinels in the Erlang forms and restores the
  columns. That maps each `_N` of a clause to `{name, macro module}`. Such variables are
  shown with their name and `macro => Module`; two `tmp`s are different variables (VALUE
  takes `macro` to pick one). Without the chunk they stay hidden as before.
- **Generated frames.** A definition whose meta has `context: Module` was defined by that
  module's `quote`; the frame gets `generated => #{macro, line}` (`file`, `file_line`
  with `location: :keep`).

## Consequences
- The variables table of the acceptance fixture (`tests/support/variables.ex`) is
  asserted exactly, including a hygienic `tmp` beside the user's `tmp`.
