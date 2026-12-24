# 1343 — Handing modules to the restorer and taking them back are acknowledged

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AG, under spec §13.0 · **Tickets:** hardening AG (review of batch AD, finding 4) · **Amends:** ADR 1310

## Context
ADR 1310's restorer (`iridis_dbg_restorer`) keeps the modules a detach left instrumented.
Two gaps could lose a module, which then stays instrumented for the VM's life:
- **Hand-over to a leaving restorer.** Detach sent the modules to `whereis(restorer)`
  without an answer. A restorer whose list had just emptied was about to exit with its name
  still registered, and the message died with it.
- **Take by a slow restorer.** A new agent asks the restorer for its modules and waits 2 s.
  A restorer busy for longer (its full restore checks every process) answered later into
  the void, unregistered and exited.

## Research
- Both are message races on one node; Erlang's answer is a monitor plus an
  acknowledgement (the `gen:call` pattern): a receiver that exits without answering is
  seen as `DOWN`.
- `unregister/1` removes a name whoever holds it, so a leaving restorer must unregister
  only its own name.
- Messages from one sender arrive in order, so a "cancel" sent after a take is read after
  it.
- Reproduced in the rules lab (OTP 29.2, `+D`): a stand-in restorer that exits at its first
  message, and the real restorer suspended for 2.5 s while a new agent starts. In both,
  on main, the module's disk code never came back after its loop ended.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Monitor and acknowledge both ways; the restorer unregisters before it leaves and takes what reached it first (chosen)** | One more message each way | No lost module | — | A restorer and an agent can both hold a module the agent gave up taking (the agent only adopts it again by its mark if a breakpoint is set there) |
| B. Wait longer in the take | — | Narrows the second gap only | Attach waits longer | — |
| C. Never exit the restorer | One idle process for the VM's life | Fixes the first gap only | — | — |

## Decision
**A.**
- **Hand-over** (`hand_over/2`): monitor the registered restorer (or a new one), send
  `{iridis_dbg_restore, Left, self(), Ref}`, wait for `{Ref, ok}`. On `DOWN` without it, try
  again (three times); after 2 s with no answer the message is still in a live restorer's
  mailbox. A new restorer that loses the race for the name exits, and the sender hands over
  to the winner.
- **Leaving** (`leave/1`): the restorer unregisters (only its own name), then takes any
  hand-over already in its mailbox and goes on, unregistered, until it is done.
- **Take**: the restorer answers, then waits up to 5 s for `{Ref, taken}`. On `taken` it
  leaves; on `{Ref, cancel}` (the agent gave up), the agent's `DOWN`, or the 5 s, it keeps
  its modules and goes on restoring them.

## Tests
Gated, `ide-runtime/tests/debug_rules_elixir.rs` (OTP 29.2, `+D`):
- `a_restorer_that_was_leaving_loses_no_module`: a stand-in that exits at its first message
  is registered as the restorer; the detach hands it the module. Now a new restorer takes
  it, and the disk code is back once the loop ends. **Main:** no restorer, and the disk
  code never came back.
- `a_restorer_too_slow_for_the_next_agent_keeps_its_modules`: the restorer is suspended
  while the next agent starts (it gives up after 2 s), then resumed. Now it keeps the module
  and restores it 0.5 s after the loop ends. **Main:** it answered into the void and
  exited; the disk code never came back within 12 s.

## Consequences
- `docs/debug-protocol.md` describes the hand-over.

## How to overrule
Go back to plain sends in `start_restorer/1` and `take_restorer/0`.
