# 1145 — Watches run once per stop, only while the user keeps them

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch M, under spec §13.0 · **Tickets:** hardening M (IEX-19) · **Related:** ADRs 0570–0578

## Context
IEX-19: in IntelliJ Elixir, watches with side effects (`Repo.insert!`, `send`) run again at
every stop, and evaluation in the paused process can crash it. Crashes were already
Covered here: evaluation runs in a separate process with a deadline, and only in trusted
folders. The open question was whether watches should re-evaluate at every stop.

## Decision
**Yes, once per stop, and nothing else runs a watch.** A watch is an expression the user
asked to see at each stop, as in VS Code, IntelliJ and Xcode. Showing a stale value from
an earlier stop would be wrong without saying so.
- A watch is evaluated in a process's top frame when that process stops, and when it is
  added (in up to 16 paused processes). It is never evaluated on a resume or a step
  request (the stop a step reaches is a stop), after it is removed, or in an untrusted
  folder.
- Watches are not kept between debug sessions. A new session starts with none, so no
  watch runs that this session's user did not add.
- Above 256 queued requests, a stop's watches are skipped (`EvalState::Skipped`).
- The field already says "Add a watch: an expression for every stop".

A "re-evaluate on stop" toggle (the issue mining's optional idea) would be a new feature,
which the hardening window (ADR 0711) excludes. Revisit if users report side-effect
surprises.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Once per stop, only while kept, never across sessions** | One batch per stop, bounded by the queue limit | The expected debugger behaviour; side effects run once per stop, as the field says | — | A side-effecting watch repeats per stop (said in the field) |
| B. Evaluate on demand only | No work at a stop | A watch becomes a console line; the value is stale until clicked | Extra clicks | — |
| C. Per-watch toggle | — | Most control | One more control per row | A feature, not a fix |
| D. Keep watches between sessions | — | Convenient | — | A watch would run in a later session without being asked |

## Tests
`crates/ide-debug/tests/values.rs::a_watch_runs_once_per_stop_and_only_while_it_exists`.
A new session has no watches. A stop with no watch evaluates nothing. An added watch is
evaluated once in the paused process. Across three stops it is evaluated three times,
never on a resume. After removal, the next stop evaluates nothing. It passes on main as
well; it holds the decision. `untrusted_projects_never_evaluate` covers the trust gate.
