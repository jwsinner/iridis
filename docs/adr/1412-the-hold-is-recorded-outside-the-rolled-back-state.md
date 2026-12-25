# 1412 — The debug agent records every test suspend and resume at once, outside the state a raising message drops

**Status:** accepted
**Date:** 2026-12-25 · **Decided by:** implementing agent for hardening batch AN, under spec §13.0 · **Tickets:** hardening AN (review of batch AJ, finding 2) · **Amends:** ADRs 1341, 1370 · **Related:** ADRs 0520, 1312, 1313

## Context
The agent handles each message under `try`. When a message raises, the agent goes on with
the state from *before* that message (ADRs 0520, 1312). ADR 1341 kept the *suspends*
outside the `try`, in `hold_tests/1` after the message. But ADR 1370 added resumes inside
it: while the agent waits for a module's first load, `let_loading_tests_go/1` resumes the
held tests that are in the middle of a code load and drops them from `held`.

If anything raised later in that message, the dropped state still listed them in `held`.
`sync_hold/1` then saw them as held already and never suspended them again, so they ran
free for the rest of the pause. This is the case ADR 1341 was meant to prevent, coming in
by the resume side. The review reproduced it, and so did this batch (below).

Trace flags set for ADR 1410's watch, and the hold timer, are the same kind of thing. They
change the VM, and a dropped state would not know they were set.

## Research
- Suspends are counted per suspender, and the VM undoes them when the suspender exits
  (ADR 1341). A resume that the agent's state forgets cannot be undone by a later sync.
- Which agent code changes the VM's view of a test: the sync (`hold_tests/1`, outside the
  `try`), `let_loading_tests_go/1` (inside: requests, the tick), ADR 1410's looks and trace
  events (inside: timer and trace messages), and detach.
- The agent already keeps one value in its process dictionary that must outlive the message
  state (`iridis_dbg_secret`). The dictionary is not rolled back by the catch in `handle/2`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The hold's whole state (held set, re-sync mark, stepping tests' states, timer, trace session) lives in the agent's process dictionary; every suspend and resume goes through `hold_pid/1` and `unhold_pid/1`, which record it together with the VM call (chosen)** | A dictionary read per message | A raise anywhere in a message cannot desynchronise the holds; a let-go marks a re-sync that survives the raise | — | Code that reads `#st` alone does not see the holds (they are not in it) |
| B. Record the released pids in the dictionary only, and in `rearm_after_crash/2` drop them from `held` and mark a re-sync (the review's first suggestion) | Same | Fixes this path | — | The next path that touches the VM inside the `try` needs its own repair |
| C. Make every suspend and resume after the message, outside the `try` | — | The let-go must happen *while* the agent waits for the load (ADR 1370), inside the message | — | Not possible for the load wait |

## Decision
**A.**
- The `#hold{}` record is stored under `iridis_dbg_hold` in the agent's process
  dictionary. It is removed from `#st`, which keeps only what a raising message may lose.
- `hold_pid/1` suspends (asynchronous) and records; `unhold_pid/1` records and resumes.
  `let_loading_tests_go/1` uses them and marks a re-sync in the same record, so
  `hold_tests/1` after the message (raised or not) suspends the tests again.
- A test-only fault point, `after_let_go`, raises right after a let-go (ADR 1312's hook).

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::a_raise_after_a_held_test_was_let_go_holds_it_again`
  (rules lab, OTP 29.2, `+D`):
  - A call is paused. The fault point is on. The fake test is held in the middle of its
    first load of `Rules.Lazy`.
  - A breakpoint in `Rules.Lazy` makes the agent load it: it lets the test go, then raises.
    The request answers `internal debugger error`.
  - Now: the test is `suspended` again 20 ms later, and `waiting` once the call continues.
  - **Main with the fault point only:** `waiting` for the whole 3 s while the call stayed
    paused. Its load finished, and it then ran free.
- ADR 1341's `a_tick_that_raised_after_holding_a_test_leaves_it_resumable` and ADR 1344's
  `detach_releases_the_tests_after_the_paused_processes` still pass.

## Consequences
- `docs/debug-protocol.md` lists the new fault point.
- ADR 1341's rule still holds: the sync suspends after the message. It now also holds by
  construction, because the record of a suspend is never dropped.

## How to overrule
Move the record back into `#st` (fields `held`, `held_for`). Then add option B's repair in
`rearm_after_crash/2`.
