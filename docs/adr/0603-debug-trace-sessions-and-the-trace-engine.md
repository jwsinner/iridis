# 0603 — Trace sessions isolated from the user's `:dbg`, and a trace engine C-20 reuses

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07, C-20 · **Related:** ADRs 0600, 0601, 0605, 0606

## Context
Raise notices, the call history and message scopes all need tracing. Users run `:dbg`
and `:recon_trace` on their own apps, and the legacy trace state is one per process: a
debugger that called `erlang:trace/3` would steal or break their sessions. C-20
("Evaluate and trace in the running app") starts after DBG-07 and needs the same kind of
engine.

## Decision
- **OTP 27+ trace sessions** (`trace:session_create/3`). Each feature has its own: the
  watcher's `receive` and callbacks, the history, and raise notices. They never see each
  other's patterns or the user's `:dbg` (the legacy session). The gated test runs a user
  `:dbg` on the cart throughout. It sees all 6 of its events, including after our
  history stops.
- **The recorder is an engine with a small API** (`iridis_dbg_trace`):
  - Calls: `start(Agent, Owner, Secret)`, `stop/2`, `options/2`, `policy/2`,
    `history_start/3`, `history_stop/3`, `history/5`, `raise_stopped/3`.
  - Replies are `{iridis_dbg_reply, Tag, R}`. Events go to `Owner` as
    `{iridis_dbg_event, Agent, {Kind, Map}}`.
  - `Agent` is only the pid whose exit ends the engine and whom events name. The engine
    reads no agent state. Its only other calls are pure functions in `iridis_dbg_beam`
    (previews, project modules, Elixir exception names) and `iridis_dbg_crash`.
  - C-20 starts one the same way and adds its own trace kinds behind the same API.
- **Re-arming.** Trace patterns are lost when a module reloads, and dev loads modules
  lazily. The recorder re-arms new and reloaded modules on a 1 s tick, comparing MD5s of
  `erlang:loaded()`. That takes about 0.4 ms for 1,300 modules; `code:all_loaded/0` costs
  4 ms because it asks the code server.
- **Limit (documented).** A raise in a module loaded less than a second earlier can go
  unnoticed. The gated test repeats its call; one call has been enough in every run so
  far.

## Alternatives
- **`erlang:trace/3` (the legacy session).** Rejected: it conflicts with the user's
  `:dbg` and `:recon`, one tracer per process.
- **A code-load hook** (to arm a module as it loads). Rejected: OTP has none. Wrapping
  the code server or `error_handler` would change how the user's app loads code.
- **One shared session for all features.** Rejected: turning off the history would
  disturb raise notices' patterns, and C-20 would inherit our patterns.
- **The engine as a gen_server in a supervision tree.** Rejected: the helper has no
  application. A plain process monitored by its agent is enough, and it dies with it.

## Consequences
- Needs OTP 27+ for the sessions, and the agent itself needs 29 (`erl_debugger`). C-20
  can use the engine on 27/28 without the debugger.
- New modules wait up to 1 s to be armed.
