# 0564 — What a step may instrument: project code, opted-in packages

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-04, under spec §13.0 · **Tickets:** DBG-04 · **Related:** ADRs 0523, 0562

## Context
Step into instruments modules on the way (ADR 0562). Instrumenting a dependency is
legitimate when the user wants to see inside Phoenix or Ecto. Doing it by default makes
steps slow (each module is a recompile) and noisy (stepping through Plug's pipeline).
Mainstream debuggers default to "my code" (debugpy's justMyCode, the JetBrains IDEs'
"step over library code").

## Decision
- **Step policy.** STEP_OPTIONS `#{project_root, packages, linger_ms}` replaces the policy
  as a whole.
  - Without `project_root`, the VM's working directory is used. That is the project for
    `mix phx.server` and `iex -S mix`.
- **Allowed modules.** A step may instrument module M if any of:
  - M is already instrumented;
  - M is instrumentable (ADR 0523) and its compile-info `source` is under the project
    root, but not under `root/deps/` or `root/_build/`;
  - M's application is in `packages`. Packages are opted in per package by name,
    e.g. `phoenix`.
- **Host.**
  - `SessionConfig.step_packages` and `DebugSession::set_step_packages`.
  - The session sends STEP_OPTIONS (root from `SessionConfig.project_root`) lazily, before
    a link's first STEP or RUN_TO. An engine from before DBG-04 answers UNKNOWN_METHOD,
    which is ignored.
- **Run to cursor is not limited by the policy.** It is an explicit choice of a line, like
  a breakpoint, so it instruments the line's module under ADR 0523's rules only. A module
  that cannot be instrumented answers `unverified` with the reason, and the process stays
  paused.

## Consequences
- By default, steps stay in project code and cost no dependency recompiles. Callbacks from
  dependencies into project code (controllers, LiveViews, GenServer callbacks) are still
  reached.
- DBG-10's UI offers "Step into package X" from a frame or a setting, and calls
  `set_step_packages`.

## How to overrule
Change the default to include everything except OTP. That is slower, and needs a
budget check.
