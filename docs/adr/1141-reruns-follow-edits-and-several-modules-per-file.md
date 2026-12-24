# 1141 — Reruns are rebuilt from the file as it is now; several modules in one file select exactly or say so

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch M, under spec §13.0 · **Tickets:** hardening M (JB-29, ELS-08, ELS-09, IEX-08) · **Related:** ADRs 0930, 0931

## Context
- **JB-29.** "Rerun test" from an earlier result reused the command built at that time,
  `mix test test/x_test.exs:5`. After lines were inserted above the test, that line
  belonged to another test. The gated test showed the old command running
  `Odd.FirstTest "test added 2"` instead of the test that was clicked. A command built
  right after a save could also use the catalog from before the save, because
  re-discovery waits for a typing pause.
- **ELS-08.** ExUnit's location filter picks, in **each** module of the file, the closest
  test at or before the line. With two modules in one file, `file:line` ran a test of the
  other module too, and nothing said so.

## Decision
1. **Relocate at click time.** `RerunCommand` keeps the test's key and the number of
   selection arguments. `Catalog::relocate` finds the test again in the current catalog
   and builds its selection anew, keeping the arguments after the selection and the
   seed. A test that is gone from a known file is refused with "This test is no longer
   in its file (renamed or removed): run the file instead". Before any command is built,
   the UI applies pending re-discovery (`Shared::flush_pending`), so a command built
   right after a save uses the saved text.
2. **Exact selection with several modules in a file.** A test is selected by location
   only when no other module in the file has a test at or before that line. Otherwise
   it is selected by name (`--only test:"…"`, an exact string). When another module has
   a test with the same name, both run and the note says so: "another module in this
   file has a test with the same name: both run".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Relocate from the catalog, by name where a location is ambiguous** | One catalog lookup per click | The clicked test runs, or a clear refusal | A note only when the selection is wider | `--only test:` matches every module's test of that name: said in the note |
| B. Always select by name | — | Same-named tests in other files of the run would match too (`--only` applies to the whole run) | — | Wider than location in the common case |
| C. Track line edits in the editor | — | Exact | — | The editor is batch K1's area; the catalog is already re-discovered |
| D. Leave it (main) | — | The wrong test runs | — | — |

## Tests
- `crates/ide-exunit/tests/catalog.rs::rerun_test_follows_edits_and_refuses_a_renamed_test`:
  `:4` becomes `:7` after three lines are inserted; a rename gives Gone; a selection
  command is unchanged.
- `crates/ide-exunit/tests/catalog.rs::several_modules_in_one_file_select_exactly_or_say_so`.
- `crates/ide-exunit/tests/truth.rs::every_target_and_rerun_selects_exactly_on_odd_names_and_shapes`
  (gated): names with quotes, a newline, Unicode, regex characters, interpolation and
  `--help`; a describe, a `for`, doctests and two modules in one file. Every node,
  FailedOnly and every `rerun_test` ran exactly its tests (50 exact, 3 wider with a note).
  The JB-29 edit is relocated, and refused after a rename.
- `crates/ide-exunit/tests/truth.rs::umbrella_apps_with_a_shared_prefix_route_to_their_app`
  (gated; ELS-09): `core` and `core_web` each run from their own app.
- IEX-08 (odd names on Unix) was Immune on main and is now tested by the odd-names
  test. Windows `mix.bat` quoting is a founder check.
