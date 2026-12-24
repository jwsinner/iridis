# 1140 — A test run is a pass only when tests passed and every finish arrived

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch M, under spec §13.0 · **Tickets:** hardening M (IEX-16, IEX-15) · **Related:** ADRs 0111, 0930

## Context
Two classes from the issue mining (`docs/testing/issue-mining/`) let a run look green when
it proved nothing:
- **IEX-16, nothing ran.** `mix test file:line` whose line matches no test (stale after an
  edit) exits 0 with every test excluded. Mix complains only for `--only` and
  `--name-pattern`. `TestRun::finish` said `Passed`.
- **IEX-15, a lost finish.** The formatter could not encode some failures: a hand-built
  stacktrace with a binary file name, or a location that is not a keyword list, hit a
  `FunctionClauseError` in `Event.frame/1`. The test's finish was never sent, a
  `formatter_error` was, and the suite still ended with status 0. A test with a state
  this host does not know (`Status::Unknown`) was counted as in progress. A failed
  `setup_all` in a module with no test left nothing to mark as invalid.

## Decision
1. **Two new outcomes.** `Outcome::NothingRan` ("No tests ran (the selection matched
   none)"): every suite finished with status 0 but no test passed or failed.
   `Outcome::Incomplete` ("Results incomplete (see the console; not a pass)"): a finish
   was lost, a state is unknown, frames were dropped, or the formatter reported an error.
   The status bar marks Incomplete as failing. `finish` decides in this order: cancelled;
   no suite; a suite not finished; any failure, invalid test, non-zero exit or failed
   module; then incomplete; then nothing ran; then passed.
2. **`Counts::unknown`** counts unknown states apart from `in_progress`.
3. **The formatter never loses a finish it can describe.** Frames accept binary or
   charlist files and any location shape, and a function that is not an atom drops only
   that frame. If a `test_finished` still cannot be encoded, a fallback event sends the
   test's identity and state with the note "<iridis: this failure could not be encoded:
   …>" and `truncated: [:failures]`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. New outcomes + formatter fallback** | Nothing measurable: a few counters at the end | A stale location or a lost finish says so instead of showing green | Two labels, the existing failing style | A host that meets a newer formatter's unknown state shows Incomplete (safe) |
| B. Treat nothing-ran as Failed | — | Says "failed" when nothing failed; the user looks for a failure that is not there | Misleading | — |
| C. Pass `--fail-on-no-tests`-style flags to Mix | — | Mix has no such flag for a location filter | — | Would differ between Elixir versions |
| D. Leave it (main) | — | Green for a run that ran nothing | — | — |

## Tests
- `crates/ide-exunit/src/rerun.rs` (`model_tests`): `a_finished_suite_where_nothing_ran_is_not_a_pass`
  and `lost_unknown_or_module_failures_are_never_a_pass`. Both failed on main
  (`left: Passed`).
- `crates/ide-exunit/tests/truth.rs::nothing_ran_halts_exotic_failures_and_broken_setup_are_never_a_pass`
  (gated): a stale location gives NothingRan (passed 0, excluded 1); `System.halt(0)` gives
  Interrupted; nine exotic failures (huge and non-UTF-8 binaries, nested and improper
  lists, a struct, a Task assertion, a hand-built stacktrace, a killed process, a deep
  throw) are each Failed with no formatter error; a failing `setup_all` or CaseTemplate
  `setup` is Failed; a compile error in `test/support` is StartupFailed and names the file.
  With main's formatter it failed: one test interrupted, formatter error
  `** (FunctionClauseError) no function clause matches`.
- `crates/ide-exunit/src/event.rs::new_methods_states_and_keys_decode_without_loss_of_the_rest`:
  an unknown method or state decodes as Unknown, and the rest of the stream still decodes.
