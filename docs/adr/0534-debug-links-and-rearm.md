# 0534 — Session links: one generation per bound connection, stale handles, and a re-arm that compares resolutions

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-03, under spec §13.0 · **Tickets:** DBG-03 · **Related:** ADRs 0062, 0520, 0530

## Context
DBG-03 acceptance: "after a helper reconnect, breakpoints are re-armed with the same
resolutions". Runtime channels do not allow reconnect (`allow_reconnect: false`): a lost
helper means a new connection, made with a new listener and token, to the same VM, or a
new run. When its owner (the helper's connection process) goes, the engine resumes every
paused process and restores modules (ADR 0520). So after a loss, nothing paused survives
and nothing is armed in the VM.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `link` = session generation, +1 per `bind`; `ProcessHandle { link, pid }`; inputs of an old link dropped; bind pipelines DEBUG_INFO + one BREAKPOINT_SET per stored breakpoint; each breakpoint remembers its previous resolution and reports `Rearm::Same` or `Changed{..}`** | Re-arm is one pipelined burst | Same rule as ADR 0062's generation-checked handles | A breakpoint that moves on re-arm is visible | — |
| B. Use the channel's connection generation | — | Generations restart per listener (new listener = generation 1 again) | — | Collisions across connections |
| C. Ask the engine for its breakpoints on reconnect | — | The engine forgot them (full detach) | — | — |

## Decision
**A.**
- `DebugSession::bind(client, lane)` or `bind_session(&mut RuntimeSession)`. Binding
  clears the paused set and pending loads, drops queued requests and moves the link
  forward.
- `resume` and `frames` check the handle's link against the published snapshot first, and
  the worker checks again. An old handle gives `CommandError::Stale { handle, current }`.
- When the lane ends, the state becomes `LinkState::Lost(reason)`, the paused set is
  cleared and breakpoints go to `Unarmed`, keeping their resolution as `prior`.
- No capability (OTP < 29 or no `+D`) gives `LinkState::Unavailable`, and no DEBUG
  request is sent. A slot held by another debugger gives `LinkState::Busy { holder }`.
- `detach` and `attach` on the same connection use the same re-arm.

## Consequences
- Reconnect test: `reconnect_rearms_with_the_same_resolutions_on_phoenix`. It covers
  verified, moved and unverified breakpoints in two modules. A request paused at the
  loss completes, the old handle is stale, and the new link stops and resumes.
- A reconnecting run (DBG-10/RT) calls `bind` with the new session; nothing else.

## How to overrule
Use the channel generation as the link, which needs unique generations across listeners.
