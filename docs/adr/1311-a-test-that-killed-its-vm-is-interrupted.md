# 1311 — A test running when its VM died is Interrupted, replacing its earlier result; cancelled runs replace nothing

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AD, under spec §13.0 · **Tickets:** hardening AD (review of the debugger and the test runner, finding 2) · **Amends:** ADR 0252 · **Related:** ADRs 1140, 0612

## Context
ADR 0252's merge rule: "excluded, interrupted and not-run never replace an earlier result
and are kept only when there is none". It was written for cancelled and blocked reruns
(TE-03: a cancelled rerun keeps the prior failure, a cancel is never a pass).

It also covered a case it was not meant for. Test X passed. It is edited so that it calls
`System.halt/0`, or crashes the VM, and run again. The run ends `Interrupted` ("the test VM
stopped"), but X itself kept its earlier *pass* in the gutter and the Tests view. The one
test that took the VM down looked green.

## Research
- `TestRun::finish` already tells the cases apart. A cancelled run is
  `Outcome::Cancelled`. A run whose suite started but never finished is
  `Outcome::Interrupted`: the VM halted or crashed, or got SIGQUIT. A run that finished
  but lost a test's finish is `Incomplete` (ADR 1140). A test still `Running` at the end
  becomes `Status::Interrupted`; one announced but never started becomes `NotRun`.
- When the run was not cancelled, a test still running at the end is the test that was
  running when the VM went away. Its earlier result describes code that no longer behaves
  that way. With `Incomplete`, its finish was lost, so its result in this run is unknown,
  not the earlier one either.
- A test the run never started (`NotRun`) tells nothing new, and its earlier result is
  still the latest knowledge. The file-version mark (ADR 0252) already flags results
  older than an edit.
- In JUnit 5's and IntelliJ's runners, a test whose JVM died shows as "terminated" or
  failed in that run, not as its previous result. VS Code's test API marks it `errored`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. When the run was not cancelled, Interrupted replaces the earlier result; NotRun and cancelled runs unchanged (chosen)** | One comparison per unfinished test at the run's end | The test that killed the VM shows as interrupted (warning mark) | The gutter matches the run's outcome | A test whose finish event was lost loses its earlier pass too, which is correct: its result is unknown |
| B. Keep the earlier result, mark it "from an earlier run" | Same | Still green, with a small badge | A green mark next to "the VM stopped" | — |
| C. Interrupted replaces in every run, cancelled ones included | Same | A cancel would erase the prior failure | — | Breaks TE-03 |
| D. Leave it | — | The reported failure | — | — |

## Decision
**A.** `Catalog::finish_run`: a test whose run status is `Interrupted` gets
`ResultStatus::Interrupted` from this run, replacing any earlier result, unless the run's
outcome is `Cancelled`. `NotRun` and every status of a cancelled run keep ADR 0252's rule.
The gutter and the Tests view show it with the "other" mark (warning colour), as any
interrupted test.

## Tests
- `ide-exunit/tests/catalog.rs::a_test_that_killed_the_vm_loses_its_earlier_pass`. X and Y
  pass. In run 2, X starts and the VM halts, and Y was announced but never started. X is
  then `Interrupted` from run 2, and Y keeps its run-1 pass. **Main:** X was
  `(Passed, run 1)`.
- `identity_and_results_survive_edits_and_cancelled_reruns` (unchanged) still holds: a
  cancelled run replaces nothing.

## Consequences
- ADR 0252's "interrupted never replaces" now reads "in a cancelled run". The catalog's
  module documentation says so.

## How to overrule
Remove the `replaces` condition in `Catalog::finish_run`.
