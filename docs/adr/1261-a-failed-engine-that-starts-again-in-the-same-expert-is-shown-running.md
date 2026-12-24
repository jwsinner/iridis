# 1261 — A failed engine that Expert starts again by itself is shown running again

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Y, under spec §13.0 · **Tickets:** hardening Y (finding 2; review of batch V) · **Amends:** ADR 1232

## Context
ADR 1232 turns Expert's engine failure lines into `Event::EngineFailed`: the status item
says "Expert: engine failed. Restart?", `accepts_requests()` is false, so no definition,
completion or diagnostics requests go, until Expert is restarted. Expert 0.2.6 starts its
engine node again by itself when the node goes down (ADR 1260), so an engine can come back
in the same process while Iridis keeps it off.

When does Expert say a start went well? Its "Starting engine node" progress ends with
"Engine node started" after a failed build too (ADR 1232), and "Failed to start project
node for …" (from `XPExpert.Project.Supervisor`) is logged just **after** that end, once
`init/1` returned its error. "Started project node for …" is logged at info, which Expert
may not forward (its window log handler has a level), and a restart after `{:nodedown, _}`
does not go through that path at all.

## Decision
- The session tracks each "Starting engine node" progress: whether a failure line came
  between its begin and end.
- After a failure, a start that ended with no failure line arms a short settle
  (`engine::SETTLE`, 5 s). A failure line in that time disarms it (and is not reported
  again). When it passes, the session logs it and sends `Event::EngineRecovered`.
- `ProjectServices` clears its failed-engine state and shows Expert's work or "ready";
  Problems' "Expert's engine did not start" goes with it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A clean start plus 5 s with no failure line (chosen)** | A timer | The engine is used again 5 s after Expert brings it back | Status follows | A failure later than 5 s after the end shows as a new failure (reported again) |
| B. Clear on the progress end alone | — | "Failed to start project node" comes after the end: the status flips to ready and back, with a second notice | Flicker | — |
| C. Clear on "Started project node" | — | Not sent on an in-process restart; not forwarded at every log level | — | Never clears |
| D. Clear on a non-empty definition answer | — | Requests are not sent while the engine is off: never asked | — | — |
| E. Leave it (ADR 1232) | — | The project runs without definitions until the user restarts Expert | Says "failed" while it works | — |

## Tests
- `crates/ide-lsp/src/tests.rs::a_failed_engine_that_starts_again_is_reported_running`
  (fake server): after a failed start, a start whose failure line follows its end stays
  failed and is not reported twice; a clean start then sends `EngineRecovered`. **Main:**
  failed, "timed out waiting for the engine runs again".
- `crates/ide-ui/src/services.rs::expert_state_tests::a_failed_engine_never_shows_as_ready`
  (unchanged): with the failure cleared the state is ready or busy.
