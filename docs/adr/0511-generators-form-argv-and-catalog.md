# 0511 — Generators: a form that builds the argv, types validated, options from the installed Phoenix

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
The ticket asks for a form for live/html/json/context/schema (context, schema, table,
fields with types, `--binary-id`, `--no-context`, …), `phx.gen.auth`,
`ecto.gen.migration`, and Igniter tasks, with field types validated. What the form offers
must match the Phoenix in `deps/`, and reading that must not run project code (the form
also opens in an untrusted folder).

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Free-text command line only | — | No validation; typos found after a run | — |
| B. Ask `mix help phx.gen.live` for options | A Mix boot per generator (~1 s) | Runs project code: trusted only | Late-loading form |
| **C. Structured form → `GenSpec` → `MixCommand`; options read statically from `deps/phoenix`'s task sources (`@switches`)** | A few file reads on a worker | Errors per input, before running | Instant form |

## Decision
- `GenSpec` (`ide_mix::generators::spec`) holds the form; `command()` returns the argv or
  every problem, each tied to its input (`SpecField`). The UI shows `MixCommand::display`
  of exactly that argv.
- Names: context and schema are module names (`Catalog`, `Admin.Item`), the schema differs
  from the context, the context is not the app's own module; table and migration names are
  `[a-z_][a-z0-9_]*`. The table fills itself from the schema (`Item` → `items`,
  `Category` → `categories`) until edited.
- Fields (`fields.rs`): name snake_case and not `id`/`inserted_at`/`updated_at`; type one of
  Phoenix 1.8's (`string text integer float decimal boolean map binary uuid date time
  time_usec naive_datetime naive_datetime_usec utc_datetime utc_datetime_usec`, plus
  `array:<inner>`, `references:<table>` (name must end `_id`), `enum:<a>:<b>` with distinct
  snake_case values); `datetime` is read as `naive_datetime`; `unique` and `redact`; no
  duplicates; blank rows skipped.
- Options default to the generator's own defaults, so an untouched form adds no option
  except two that prevent a prompt: `--merge-with-existing-context` (on by default,
  untickable) and auth's `--live`/`--no-live` (always one of them). Each option shows the
  flag it adds. An option the installed Phoenix's `@switches` lacks is disabled and never
  emitted (`Supported::scan`, from `phx.gen.{context,schema,auth}.ex`).
- Catalog (`catalog.rs`, static): the built-in generators present in `deps/`
  (`phoenix` for `phx.gen.*`, `ecto_sql` for `ecto.gen.migration`), other `phx.gen.*`
  tasks, `deps/igniter`'s tasks, and any dependency's `*.install` task whose source uses
  `Igniter.Mix.Task`. Igniter tasks get `--yes` (the preview is the confirmation).
- Task arguments are split like a POSIX shell for words, quotes and backslashes
  (`split_args`; an unclosed quote is an error).

## Consequences
Unit tests cover every validation and the argv for each generator. A newer Phoenix with new
options still works: unknown options are simply not offered.
