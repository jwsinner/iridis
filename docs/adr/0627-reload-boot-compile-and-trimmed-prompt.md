# 0627 — Fast iteration: the session's boot compile is not a reload, and an IEx prompt read from a trimmed terminal row is idle

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0470–0473 (C-10), 0620

## Context
The new-project journey (Run in IEx → edit → save → Recompile) found two bugs in
`ide-mix::reload`.

1. **Every start said "reloaded".** `mix run --no-halt` and `iex -S mix` compile the
   project before they start the app. Mix's compile notification came from the
   session's own OS pid, so `Iteration::compiled` recorded `Loaded`. The console header
   showed "reloaded" right after Run, with no change made, and the log said "loaded the
   change".
2. **Recompile never typed at an idle prompt.** `ide-term`'s `cursor_line()` returns the
   cursor's row with trailing blanks trimmed: `"iex(1)>"`, cursor at column 8.
   `prompt_state` took the prompt to end at column 7, so it read the cursor as being past
   typed input. Recompile answered "IEx has unsent input" every time.

## Research
- Mix compiles the project before `app.start` in both `mix run` and `iex -S mix`.
  Phoenix's code reloader compiles only on a request after a change.
- IEx's prompt is `iex(N)> `, with one trailing space. Terminal grids store blanks, and
  `cursor_line` trims them for matching.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. In `Iteration::compiled`: an own compile with no save pending, no Recompile in flight and no earlier outcome is `Applied::Booted` (state unchanged). In `prompt_state`: a row ending in `>` ends its prompt one column later** | None | Correct badges; Recompile works | No false "reloaded" | A first manual `recompile` typed by the user with nothing saved through the IDE counts as boot |
| B. Ignore compiles until the app reports started | — | Needs the helper's start signal on every path | — | More coupling |
| C. Make `cursor_line` keep trailing blanks | — | Other callers match trimmed rows | — | Wider change in `ide-term` |

## Decision
- **A.**
- Unit tests cover both:
  - `the_boot_compile_is_not_a_reload`;
  - `prompt_state("iex(1)>", Some(8))` is Idle; with the cursor at column 10 it is
    HasInput.
- `iterate_flow` logs why a Recompile was not sent, with the row and column, for
  diagnostics.

## Consequences
- The new-project journey checks both:
  - no "loaded the change" before the edit;
  - a new one after Recompile.
- The runtime-view journey checks that a fresh Run shows no "reloaded".

## How to overrule
Revert the `Booted` branch in `ide-mix/src/reload.rs` and the `+ 1` in `prompt_state`.
