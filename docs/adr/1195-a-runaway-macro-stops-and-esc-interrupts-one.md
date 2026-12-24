# 1195 — A macro that never ends stops at the step cap with a message; Esc or Ctrl-C stops a running one

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review finding 7) · **Related:** ADRs 1130 (macro undo), 0670

## Context
The editor runs at most 200,000 engine steps per batch of keys. A recursive macro that
never fails (`qaqqar-@aq@a` on a line that `r` can always change) reached the cap and
stopped silently, with its replay keys still queued and its undo group open: the next key
typed ran behind the rest of the replay, and an undo could take the whole run with later
typing. Vim stops a recursive macro when a command fails (`:help recursive_mapping`,
`:help q`), and Ctrl-C interrupts a running one (`:help CTRL-C`).

## Decision
- **At the cap** the adapter calls `Vim::interrupt`: the replay and mapped keys queued are
  dropped, the pending command is reset, the macro's undo group closes, and the status bar
  shows "Macro stopped after 200,000 steps: nothing in it failed, so it would not end". The
  adapter allows 64 more steps for that to run.
- **Esc, `<C-[>` or Ctrl-C typed while replay keys are queued** interrupt the same way
  ("Macro interrupted"). The typed key does not then run as a normal-mode key.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Interrupt at the cap and on Esc/Ctrl-C** | No cost per step | The keys typed next run; one undo per macro | A message says what happened | — |
| B. Lower the cap | — | Long legitimate macros stop | — | — |
| C. Run macros on a timer, yielding to typing | Async engine | — | — | The pure engine (ADR 0670) becomes stateful across frames |

## Tests
`vim::tests::hr::a_runaway_macro_stops_and_gives_the_keys_back` (main: no message, the
replay still queued) and `esc_or_ctrl_c_interrupts_a_running_macro` (main: the replay ran
to the end, `a!\nb!\nc!\nd!\ne!`).
