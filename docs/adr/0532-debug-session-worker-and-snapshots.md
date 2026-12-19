# 0532 — DebugSession: one worker owns the model, a waiter decodes answers, snapshots are published by pointer swap

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-03, under spec §13.0 · **Tickets:** DBG-03 · **Related:** ADRs 0062, 0430, 0530, 0531

## Context
DBG-03: "`DebugSession` per `RuntimeRun` that can hold many paused processes (non-stop);
nothing on the UI thread; workers decode with bounds, model swapped by pointer". The UI
reads the debug state on every frame. Commands (set breakpoint, continue, frames) must
return at once. A stop must reach the model in well under the 10 ms `debug.break` budget.

## Research
- `arc-swap` 1.9.5 (MIT OR Apache-2.0) is already in `Cargo.lock` through `gix-odb`. A
  `load_full()` is an atomic load plus a refcount increment, and it never blocks. Hot-crate
  rules ban `Mutex` and `RwLock`.
- `RuntimeClient` requests are `PendingReply`s that block in `wait()`. Waiting on them from
  the thread that applies events would delay stops behind slow answers (BREAKPOINT_SET
  can take tens of ms while it instruments a module).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Worker thread owns the `Model`; a waiter thread waits for answers FIFO and decodes them; inputs (commands, lane wake-ups, replies) through one bounded channel; snapshot = immutable `DebugSnapshot` of `Arc` tables, published with `ArcSwap::store` + `notify`** | Stops applied as soon as the lane wakes the worker; UI reads never wait | Model is plain data, unit-testable; one place mutates it | One redraw per burst (coalesced) | Two threads per session |
| B. Model behind a lock, UI reads under it | — | Familiar | Frame waits for a long apply | Banned in hot crates |
| C. Everything on the runtime session's poller | No new threads | — | Stops wait for the UI's poll | Breaks ADR 0530's point |

## Decision
**A.**
- **`DebugSession::start(config, notify)`** spawns two threads: `iridis-debug` (the
  worker) and `iridis-debug-wait` (the waiter). Every method sends an input with
  `try_send` and returns at once. A full queue (1024) gives `CommandError::Busy`.
- **Worker loop:** drain the lane, take up to 256 inputs, drain the lane again, then
  publish once. Then it sends what the model queued, up to 8 DEBUG requests in flight
  (the connection's 16 are shared with the runtime views). A request refused for lack of
  slots is retried after 5 ms.
- **Ordering:** each answer and event carries the helper's sequence number. An answer
  older than the event that last changed a breakpoint or a paused process is ignored for
  that entry. An example is a `pending` SET answer arriving after its BREAKPOINT_RESOLVED.
- **Non-stop paused set:** sorted by pid. It holds at most 4,096 processes; more are
  counted in `Stats::paused_dropped`. Each entry holds `Arc<Stop>` (decoded frames and
  top variables), the frames asked for since, `resuming`, and `StopTiming` (t_hit and
  t_sent from the VM; lane pop and model time on the host).
- **Snapshot:** `DebugSnapshot { version, link, state, breakpoints, paused, pending,
  files, modules, nodes, stats, last_error }`. The tables are `Arc<Vec<_>>`, copied on
  write only when they change.
- **Drop:** sends DEBUG_DETACH (the engine resumes everyone and restores modules), waits
  up to 2 s, and joins the worker.

## Reasoning
1. **Performance.** Stop path: reader → lane → notify → worker wakes → decode, apply,
   publish → notify. Measured in `docs/perf/dbg-03-session.md`.
2. **Developer experience.** The `Model` has no I/O and no threads. Integration tests drive
   it through a fake helper on the real channel (`tests/session.rs`).
3. **UI polish.** The UI reads a consistent snapshot each frame with no locks. A burst of
   stops (300 in a test) becomes a few publishes.

## How to overrule
Replace the worker with polling from the UI's executor; the `Model` API stays.
