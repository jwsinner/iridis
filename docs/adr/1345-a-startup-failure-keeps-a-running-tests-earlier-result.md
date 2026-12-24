# 1345 — A run that ends in a startup failure keeps a running test's earlier result

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AG, under spec §13.0 · **Tickets:** hardening AG (review of batch AD, finding 6) · **Amends:** ADR 1311

## Context
ADR 1311 lets a test still running at the end of a run replace its earlier result with
Interrupted, unless the run was cancelled: its VM died while it ran. A run also ends
`StartupFailed` with a test running: Mix loads test files while async tests already run,
and when another file fails to compile it shuts the suite down (`SuiteAborted(":shutdown")`
and a non-zero exit, `TestRun::finish`). That test did nothing wrong, but its earlier pass
was replaced with Interrupted.

## Research
- `TestRun::finish`: unfinished suites give `StartupFailed` when a suite was shut down
  (`:shutdown`) and the exit is non-zero, otherwise `Interrupted` (a crash or halt). A test
  `Running` at the end can also end a run `Incomplete` or `Failed` when its finish event was
  lost; its result in that run is unknown (ADR 1311).
- The compile error is the run's failure, shown as such in the run's outcome and console.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Cancelled and StartupFailed runs keep the earlier result; the others (VM died, a lost finish) replace it (chosen)** | None | The test keeps its pass; the run says what failed | — | — |
| B. Replace only for `Interrupted` and `Incomplete` | None | Same here | — | A lost finish in a run that also failed (`Failed`) would keep the earlier result, unlike ADR 1311's reasoning |
| C. Leave it | — | A passing test shows Interrupted after an unrelated compile error | — | — |

## Decision
**A.** `Catalog::finish_run` replaces an earlier result with Interrupted unless the run's
outcome is `Cancelled` or `StartupFailed`.

## Tests
- `ide-exunit/tests/catalog.rs::a_compile_failure_elsewhere_keeps_a_running_tests_earlier_result`:
  X passed; in run 2 X starts, the suite is shut down, the exit is 1 (`StartupFailed`), and
  X keeps `(Passed, run 1)`. **Main:** `(Interrupted, run 2)`.
- `a_test_that_killed_the_vm_loses_its_earlier_pass` (ADR 1311) and the cancelled-run test
  still pass.

## Consequences
The catalog's module documentation says so.

## How to overrule
Drop `StartupFailed` from `says_nothing` in `Catalog::finish_run`.
