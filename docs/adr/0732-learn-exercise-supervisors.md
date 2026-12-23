# 0732 — Learn Elixir exercise 8: supervisors, done with the graph; Phoenix becomes exercise 9

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06, N-01 · **Related:** ADRs 0690, 0691

## Context
"The N-01 learning project gets an exercise using the graph (kill a worker, watch the
restart, read the strategy)." The project had seven offline exercises and an optional
Phoenix one (8).

## Decision
- **Exercise 8, Supervisors** (`lib/<app>/bakery.ex`, `test/exercises/08_bakery_test.exs`):
  the project now has an application that starts `Bakery`, a `:rest_for_one`
  supervisor of three named workers started in order (`Pantry`, `Oven`, `Till`). The
  module docs walk through the graph: Run, Show Runtime, Graph, search "bakery", Kill
  Process on the oven, watch which workers flash with their old PIDs. The learner writes
  `strategy/0` and `restarted_when/1`.
- **The tests observe, not assert a constant.** `strategy/0` is checked against the
  supervisor's own state (`:sys.get_state/1`), and `restarted_when/1` against which
  workers come back with a new PID after the test kills one (synchronised through
  `Supervisor.which_children/1`). Unsolved, they fail with the exercise's message before
  anything is killed.
- **Phoenix is exercise 9**, still opt-in. The progress tally is sized from the catalog.
- **Offline.** Nothing new is fetched; the gated Elixir test (1.19 and 1.20) checks both
  the unsolved messages and the reference solution.

## Alternatives considered
- **Appending the exercise as 9 after Phoenix.** Without Phoenix the project would have
  exercises 1–7 and 9.
- **A test that compares `strategy/0` to `:rest_for_one`.** It gives the answer away in
  the file the learner reads first.
- **Starting the bakery from the test** (`start_supervised!`). Then nothing would be
  running to look at in the graph when the learner Runs the project.
