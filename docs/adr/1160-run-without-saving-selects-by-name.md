# 1160 — Run Without Saving selects the tests of an unsaved file by name

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (batch M follow-up) · **Related:** ADRs 0094, 0272, 1140, 1141

## Context
The test catalog is discovered from the editor's text (after a typing pause), but **Run
Without Saving** runs Mix on the file as it is on disk. A test picked by its location
(`mix test file:line`) is the test at that line *on disk*. Mix picks the closest test at or
before the line in each module. After an unsaved edit that moves lines, the run selects
a neighbouring test.

On main, a file with three tests `a`, `b`, `c` and one unsaved comment line typed above
them, with the cursor in `b` (editor line 5), ran `mix test test/demo_test.exs:5`. On disk
line 5 is test `c`, and real Mix ran `{Unsaved.DemoTest, "test c"}`.

## Decision
1. **Tests in a file with unsaved changes are selected by name.** For the files the
   user chose to run without saving, `Catalog::command_for(target, unsaved)` does the
   following:
   - a test becomes `--only test:"<name>"`;
   - a describe becomes `--only describe:"<name>"`;
   - a line becomes the test the line is in, in the editor's text: the innermost node at
     the line, else the closest test before it in its module, as Mix would pick on a
     saved file;
   - a generated test (no name to select) becomes its module's filter.
   The command's note says why: "the file has unsaved changes and the run uses the saved
   file, so the test is picked by its name". Saved files keep locations, exactly as
   before.
2. **A line in no test is refused.** When the cursor is above every test of an unsaved
   file, the run is refused with "the cursor is not in a test, and the file has unsaved
   changes: put the cursor in a test, or save first". It does not guess.
3. **A test that exists only in the editor is Nothing Ran, not Failed.** `--only` that
   matches nothing makes Mix exit 1 with nothing executed. The outcome rules now check
   for this before "exit status not 0 → Failed": a non-zero exit with no test passed,
   failed, interrupted or unknown, no lost events and no formatter errors is
   `NothingRan`. Failures, invalid tests and module failures still come first, so a real
   failure is never hidden.
4. Failed-only reruns, Rerun Last, the Debug Test glue and the queued run all pass the
   unsaved files. Each reads the editor's text for them first, so the catalog's names are
   the editor's.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. By name in unsaved files (chosen)** | One rediscover of each dirty test file before the run (the editor's text is in memory) | Runs the test the cursor is in, whatever was typed above it | The note says why the command looks different | A renamed, unsaved test is not on disk: the run says Nothing Ran |
| B. Map editor lines to disk lines with a diff | A diff per run | Exact while the test exists on disk | No note needed | Wrong when the test's own lines changed; complex |
| C. Refuse Run Without Saving for test files | — | Forces a save the user declined | A dead end | Loses the reason the prompt exists |
| D. Leave it (main) | — | Runs a different test, silently | — | A false pass of the wrong test |

## Tests
- `crates/ide-exunit/tests/catalog.rs::run_without_saving_selects_the_test_the_cursor_is_in`.
  It records main's command (`test/demo_test.exs:5`, which is test `c` on disk). It then
  checks the name filter for `b`, the refusal above the first test and the closest test
  below the last one.
- `crates/ide-exunit/tests/truth.rs::run_without_saving_runs_the_test_the_cursor_is_in`
  (gated, real Mix). Main's command ran `test c`; the new one runs `test b`. A test added
  only in the editor gives `NothingRan`.
