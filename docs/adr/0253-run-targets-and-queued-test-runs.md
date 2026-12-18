# 0253 — Run targets as exact commands, and test runs through the job queue

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase D core, under spec §13.0 · **Tickets:** D-02

## Context
TE-02: run suite, app, file, describe block or test from the tree or gutter with `mix test`
locations and filters, from the correct app directory in umbrellas; cancel is never a pass.
TE-04 adds the two same-seed reruns and "rerun all failed" (ADR 0094 implements them on a
run's model). MX-05 / ADR 0170: IDE jobs on one build root never overlap; runners that
spawn themselves (ide-exunit) take a `JobQueue::reserve` reservation; the GUI checklist of
C-05 step 4 asks test runs to reserve first. "Failed only" must be defined over what the IDE
shows, which spans runs (the catalog, ADR 0252).

## Research
- `ExUnit.Filters` (Elixir 1.19/1.20, Apache-2.0, behaviour only): `file:line` keeps, *per
  module*, the test whose line is the closest at or before the given line, or every test of a
  describe starting at that line. A file with two test modules therefore selects one test in
  each. `--only module:<Name>`, `describe:<name>`, `test:<name>`, `doctest:<Module>` compare
  `to_string` of the tag (with `Elixir.` stripped). Locations replace include/exclude filters
  (ADR 0094); a plain file path does not, so tags excluded by `test_helper.exs` stay excluded.
- `mix test apps/<app>/test/x_test.exs:N` from an umbrella root runs that location in that
  app (ADR 0094, verified in A-11).
- `Reservation::attach_run` takes the supervisor's `RunId` and copies the real argv from the
  audit log; `note_stderr_line` feeds Mix-lock detection; dropping releases the build root.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `Catalog::command(Target)` → `RunRequest` (locations when exact, name/describe/module filters when the file has several modules or a line is shared); `TestJob` = reservation + `ExUnitRunner::start` on grant** | Exactly the intended tests run; one reservation per run, no extra process | One call per gutter/tree/palette action; the queue's states come for free; trust enforced by `TrustedProject` | The command shown is the one that runs; queued and "waiting for Mix" states visible | Filters and locations cannot be mixed, so failed-only may run siblings (noted) |
| B. Always `--only test:<name>` | — | Simple | Long commands | Duplicate names across modules in one file select both |
| C. `mix test --failed` for failed only | — | Short | — | Reruns the last terminal run's failures, not the IDE's (ADR 0094) |
| D. Start runs directly, rely on Mix's lock | — | Less code | Shows "waiting for Mix" for the IDE's own jobs, no queue position | MX-05 requires visible IDE queueing |

## Decision
Option A.
- Targets: `Suite` (root), `App`, `File`, `Line(file, line)`, `Node` (module, describe,
  test, doctest or generated placeholder), `FailedOnly` (the catalog's current failures).
  A module is always `<file> --only module:<Name>`: like test and describe locations it is
  an explicit selection, so it overrides `test_helper.exs` excludes (a plain path would
  not). Checked against real Mix: all 72 node and failed-only targets of the library and
  umbrella fixtures select exactly their tests (`tests/phase_d.rs`).
  Each command runs from the app directory (root-relative `apps/<app>/…` paths from the root
  when failures span apps). A `note` says when a command selects more than the target.
- `TestJob::start(queue, runner, project, toolchain, project_root, request, opts, job)`
  reserves `JobKind::Test` (`MIX_ENV=test`, origin `User`, app, source version, build path,
  env names); `next_event` starts the run on grant, attaches it, forwards stderr lines, and
  finishes the reservation with the exit. Cancel while queued withdraws the reservation and
  ends `Outcome::Cancelled` with nothing spawned; cancel while running cancels the run.

## Reasoning
1. **Performance.** No test runs that were not asked for (a shared line or a second module
   in a file would otherwise rerun extra tests); a user test never waits behind an IDE compile
   of the dev build root (separate lanes per `MIX_ENV`), and queued work costs nothing until
   granted.
2. **Developer experience.** The GUI maps each click to a `Target` and gets the run request,
   the display text and an optional note; queueing, records, Expert's priority (ADR 0171) and
   revocation all come from the C-05 queue without new code paths.
3. **UI polish.** Commands are short where Mix allows (`file:line`) and exact otherwise; the
   queue position and Mix-lock waits are visible states, not a spinner.

## Consequences
- `TestJob` consumes `RunEvent`s as `TestJobEvent::Run(…)` and returns its own `Finished`.
- File, app and suite targets are plain paths and keep `test_helper.exs` excludes (Mix CLI
  behaviour); the GUI shows the excluded tests as such.

## How to overrule
Use name filters everywhere by making `pick` return `Pick::Filter` for tests; or bypass the
queue by calling `ExUnitRunner::start` directly (loses MX-05 queueing).
