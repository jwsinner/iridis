# 0550 — The debug engine reports its features; the UI enables what it reports

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 (DBG-04–07 add to the list) · **Related:** ADRs 0525, 0532, 0534

## Context
DBG-10 draws the whole debugger now: steps, pause, evaluate, watches, conditional, log
and hit-count breakpoints, pipeline stages, mailbox, callers, raise and crash events, and
history. The DBG-02/03 engine has line breakpoints, stops, frames, process scope, continue
and detach. The rest arrives with DBG-04–07. The ticket says what is enabled must follow
what the engine reports, not flags compiled into the IDE. A newer helper on an older IDE,
or the reverse, must not show buttons that do nothing.

## Research
- DAP has the debug adapter answer `initialize` with `Capabilities`, such as
  `supportsStepBack` and `supportsConditionalBreakpoints`. Clients such as VS Code grey
  out or hide what is missing. JetBrains' XDebugger asks the `XDebugProcess` per action.
- The helper's `DEBUG_INFO` answer (ADR 0525) is the first thing the session asks after
  a bind (ADR 0534), so a list there costs no extra round trip.
- ADR 0525's capability bit 6 already says "debugger present". A bit per feature would
  use up the 64-bit capability word, and would mix the channel's capabilities with the
  engine's.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `features` atom list in the `DEBUG_INFO` answer** | One list per bind; a `u32` bitset in the snapshot | Engine tickets add one atom; the UI enables itself | Disabled controls say why | None found |
| B. Capability bits on the channel | Same | Spends the channel's word; two places to change | Same | Bits run out |
| C. Infer from `schema` | Same | Every engine change needs a schema bump and an IDE table | Same | Version tables drift |
| D. Compile-time flags | — | Rebuild to enable | — | What the ticket forbids |

## Decision
- **A.** The engine answers `DEBUG_INFO` with `features => [line_breakpoints,
  process_scope, continue, frames, detach, modules_changed]` (`iridis_dbg.erl`,
  `?FEATURES`).
- `ide_debug::features::Features` is a `u32` bitset of 21 named features: the six above,
  plus `step`, `run_to_cursor`, `pause`, `evaluate`, `watches`, `conditions`,
  `log_points`, `hit_counts`, `value_pages`, `pipeline_stages`, `mailbox`, `callers`,
  `break_on_raise`, `crash_events` and `call_history`.
- Unknown names are ignored, so a newer engine is safe.
- An engine that sends no list (schema 1 before this ADR) gets `Features::SCHEMA_1`, the
  six it is known to have.
- `DebugSnapshot.features` is `NONE` until attached.
- The panel, the toolbar, the palette commands, the gutter's breakpoint editor and the
  tabs read the snapshot's features. A missing feature is drawn disabled, with a tooltip
  such as "Step Over — not supported by the attached debug engine yet". Tabs without
  their feature show an empty state that says what will appear there.
- The same pass adds `initial_call` to each paused process: proc_lib's `'$initial_call'`,
  else the VM's. The process list uses it to name processes that have no registered name.

## Consequences
- DBG-04 enables stepping by adding `step` to `?FEATURES`. No IDE change is needed beyond
  the commands themselves.
- `docs/debug-protocol.md` documents both keys.

## How to overrule
Pick B or C. Only `Model::attached` and the `info` decoder change; the UI reads
`Features` either way.
