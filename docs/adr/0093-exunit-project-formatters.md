# 0093 — Keeping the project's ExUnit formatters next to the IDE's

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11, under spec §13.0 (lead agent reviews) · **Tickets:** A-11

## Context
Spec §8.7: the IDE's formatter is "added with `mix test --formatter`, alongside the
project's configured formatters so normal console output is preserved". Projects configure
formatters in `test/test_helper.exs` (`ExUnit.start(formatters: [...])`,
`ExUnit.configure(formatters: [...])`, commonly for JUnit output in CI) or in config
(`config :ex_unit, formatters: [...]`).

## Research
`Mix.Tasks.Test.do_run/3` (1.19.7, 1.20.5): command-line options are applied with
`ExUnit.configure(ex_unit_opts)` **before** requiring `test_helper.exs` and **again after**
it ("so the task options override test_helper.exs"); `--formatter` options become
`formatters: [...]`. So any `--formatter` replaces the whole list, including what
`test_helper.exs` or config set. Verified with the umbrella fixture: `notify`'s helper sets
`[ExUnit.CLIFormatter, Notify.CountingFormatter]`; the counting formatter's line
(`notify-counting-formatter: N tests`) is printed by plain `mix test`, disappears with
`mix test --formatter ExUnit.CLIFormatter`, and is back with the decision below
(integration test `umbrella_app_directory_run_keeps_project_formatters`). A formatter module missing from
an app (umbrella runs share one command line) is skipped by ExUnit
(`EventManager.add_handler` errors are ignored).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Host reads the project's formatter list statically (top-level literal lists in `test/test_helper.exs`, then `config/test.exs`, `config/config.exs`) and passes each with `--formatter` after the IDE's; `ExUnit.CLIFormatter` if none or if the list is computed** | A file read before spawn (~µs) | Mix starts exactly the formatters plain `mix test` would; no proxying; works untrusted (nothing executed); the source is reported (`ProjectFormatters::source`) | Console output always kept; the UI can say "project formatters configured dynamically in test_helper.exs:3, using the CLI formatter" | Conditional configuration (`if System.get_env("CI")`) falls back to the CLI formatter |
| `--formatter Iridis --formatter ExUnit.CLIFormatter` only | — | Simplest | Console kept | Project formatters (JUnit, custom) silently dropped |
| Set the IDE formatter as the `:ex_unit` app-env default (`-ex_unit formatters …`) | — | No `--formatter` at all | — | Any project that configures formatters (or a user `--formatter`) drops the IDE's: no events |
| The IDE formatter discovers and proxies the project's formatters at run time | Extra message hop per event per formatter | Must re-evaluate `test_helper.exs`/config (runs user code twice) or still parse statically; lifecycle and crash semantics of proxied formatters | — | Subtle differences from plain `mix test` |

## Decision
`ide_exunit::project::detect` (and `detect_umbrella` for a root run: the union over
`apps/*`, using the root `config/`) returns the formatter list and its source:
`Arguments` (the run's own `--formatter`s win, as in Mix; the IDE adds only its own),
`File(path, line)` for a literal list in a statement starting in column 0
(`ExUnit.start(`/`ExUnit.configure(` in the helper, `config :ex_unit,` in config), the last
such occurrence winning; `Dynamic(path, line)` for anything else mentioning `formatters:`
(falls back to `ExUnit.CLIFormatter`); `Default` (`ExUnit.CLIFormatter`). The runner spawns
`mix test <args> --formatter Iridis.ExUnitFormatter --formatter <each>`.

## Reasoning
Performance is unaffected. Developer experience decides: the command keeps every formatter
a plain `mix test` would start, Mix itself starts them (no reimplementation), and the
fallback is visible rather than silent. Executing project code to learn the list would make
runs depend on side effects of config files; the static reader covers the common literal
forms.

## Consequences
- The run exposes `Run::formatters()`; the D-02 UI should show `Dynamic` as an info note.
- Custom `test_paths` (not `test/`) are not read yet; they get the CLI formatter.

## How to overrule
Replace `detect` with a fixed `[ExUnit.CLIFormatter]` (accepting dropped project
formatters) or with a dry-run probe; the runner's interface (`RunOptions::formatters`)
already allows the GUI to pass an explicit list.
