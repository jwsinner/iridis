# 1086 — Format on save leaves alone the files `.formatter.exs` keeps out

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch I, under spec §13.0 · **Tickets:** hardening I (ELS-02, IEX-17) · **Related:** ADRs 0360–0363, 1083

## Context
Projects keep some files out of `mix format`. Examples:
- vendored code;
- generated schemas;
- legacy files listed in `excludes`;
- everything, with `inputs: []`.

`mix format` without arguments formats only what `inputs` list. Format on save asked
Expert, or `mix format --stdin-filename <file>`. Both format any file they are given, as
`mix format <file>` does. Saving such a file therefore churned it, which
`mix format --check-formatted` would never do (catalogue ELS-02; elixir-lsp/elixir-ls#275,
vscode-elixir-ls#492, expert-lsp/expert#453).

The rules come from `Mix.Tasks.Format` in Elixir 1.20.5 (`expand_dot_inputs`,
`eval_subs_opts`):
- `inputs` and `excludes` (from 1.19) are `Path.wildcard` patterns with `match_dot: true`,
  relative to their `.formatter.exs`.
- `subdirectories` names directories that have their own `.formatter.exs`. Each is read
  the same way, recursively, and one without a `.formatter.exs` is skipped.
- A file is formatted when some level's `inputs` match it and that level's `excludes` do
  not.

## Decision
- `ide_mix::format::inputs::check(project, file)` applies those rules without running
  anything. It reads the `.formatter.exs` files statically, with the same tree-sitter
  literal reader as `mix.exs` (`files::formatter_exs`), and matches with `globset` (`*`
  within a path component; `**`, `{a,b}`, `?` and `[a-z]` as in Elixir). It returns one
  of three verdicts:
  - `Included`. The inputs match. Also when there is no `.formatter.exs`, or one with
    neither `inputs` nor `subdirectories`, because it then has no opinion.
  - `Excluded(.formatter.exs)`.
  - `Unknown`. A relevant value is computed by code, or a pattern leaves its directory.
    Only evaluating the file would tell.
- On save, before Expert or `mix format` are asked for the text, the formatting task asks
  `check` on the background thread, for the directory `mix format` runs in
  (`format::project_dir`). For `Excluded`, the file is saved as it is, with the notice
  "Saved x.ex, not formatted: .formatter.exs leaves it out of its inputs". Expert's
  request is cancelled.
- `Unknown` formats as before, with a debug log line. Evaluating a computed
  `.formatter.exs` would mean a BEAM start on every save.
- Format Document still formats any file, as `mix format <file>` does.
- `globset` 0.4.22 (Unlicense or MIT) becomes a direct dependency of `ide-mix`. It was
  already in the tree through `ignore`.

Plugins whose dependencies are not compiled were already handled: the runner reports
"Formatter plugin … is not compiled" and formats nothing. The gated test
`errors_leave_nothing_to_apply` covers it. Umbrella and per-app configurations were
already used for the formatting itself (`umbrella_subdirectories_pick_their_formatter`).
They now also decide which files are formatted at all.

## Alternatives considered
- **Ask the runner for the expanded inputs, then cache them by the files' timestamps.**
  This is exact for computed configurations. It costs a BEAM start (about 0.4 s) on the
  first save and after each `.formatter.exs` edit, and it needs a cache to invalidate.
- **Re-implement it in the runner only.** The Expert route, which serves most saves,
  would still format excluded files.
- **Skip formatting when the file is outside `lib`, `test` and `config`.** That is a guess
  where the project states the answer.

## Consequences
- The cost per save is a parse of each `.formatter.exs` on the way: the top one plus the
  subdirectories that are ancestors of the file. That is under a millisecond for usual
  projects, and it runs off the UI thread.
- A computed `inputs` formats every file on save, as before.
- Tests:
  - `format::inputs::tests` (unit tests);
  - the gated `inputs_agree_with_mix_format` in `crates/ide-mix/tests/format.rs`. It runs
    real `mix format` on a flat project with `excludes`, an umbrella with per-app
    inputs, and `inputs: []`, and the verdict agrees for all eight files. On main every
    one of them was formatted on save.
