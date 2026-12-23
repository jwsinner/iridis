# 0831 — Credo and Dialyzer runs go through the C-05 queue as user jobs in their own `MIX_ENV`

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0170, 0255, 0830, 0834

## Context
The C-05 queue holds one writer per build root (dev and test are separate lanes), applies
trust, records every run, and lets IDE background work yield to user work. Credo and
Dialyzer compile the project (`task_compiles` is true for both), so they write the build
root. Test runs use the test build root.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. `Origin::Ide` (background) | yields to user builds | counted as a redundant IDE compile; a save run could wait behind Expert's builds | — | — |
| B. `Origin::User`, in the dependency's `MIX_ENV` (dev unless `only:` excludes it), with the probe's build path | dev lane: never queued in front of, or behind, a test run (test lane) | the same environment as `mix credo` in a terminal; on-demand runs listed in the RUN dock with output and Cancel | — | a save run queues behind a user's dev build (correct: it needs the compiled code) |
| C. A separate `MIX_BUILD_PATH` for lint runs | no contention at all | a second full compile of the project and its deps on first use | — | doubles `_build` on disk |

## Decision
B. Save runs are user jobs too, as stale test runs are (ADR 0255): the user's save asked for
them.

- The environment is `dev` when the dependency is available there (no `only:`, or `only:`
  includes `:dev`), else its first `only:` environment.
- The request carries the probe's build path for that environment, the umbrella child's
  directory and app when it is declared there, and the save generation as source version.
- On-demand runs are added to the RUN dock (title "Credo" / "Dialyzer"). The bottom panel
  is not switched: Problems shows the result. A save run is added only when it fails, so
  its output can be read.
- Cancel calls `JobHandle::cancel`. Revoking trust ends the jobs through the queue's
  `revoke` (`ProjectServices::revoke`), and the window resets its run state.
