# 0833 — Dialyzer: `mix dialyzer --format dialyxir`, Dialyxir's own PLT cache, progress from its step lines

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0831, 0832

## Context
Dialyzer needs a PLT: the core PLTs (Erlang, Elixir) and the project's dependency PLT.
Dialyxir builds them on the first run (64 s to 220 s measured, see below) and reuses them
later (2 to 4 s). The ticket asks for build progress and a cached PLT.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. An IDE-owned PLT cache (`--plt` paths under the app's data folder) | could share core PLTs across projects | the user's `mix dialyzer` would build its own PLTs again; `plt_core_path` / `plt_local_path` in `mix.exs` ignored | — | two caches to invalidate |
| B. Let Dialyxir cache as configured (`plt_core_path` default `MIX_HOME`, `plt_local_path` default `_build/<env>`); show progress parsed from its stdout | core PLTs shared with every project on the same OTP/Elixir, as on the command line | the user's config applies; a PLT built in the IDE is used by the terminal and the other way round | a step-by-step progress line | Dialyxir's wording can change |
| C. Run `dialyzer` directly | no Mix VM | rebuilds what Dialyxir does (paths, apps, ignore file) | — | ignores `.dialyzer_ignore.exs` |

## Decision
B. `mix dialyzer --format dialyxir --ignore-exit-status`.

- **Parsing:** `dialyzer::parse` reads the long format from stderr: a `file:line:name` (or
  `file:line:col:name`) header, the body, and a rule of underscores. A header with its
  message on the same line (the short format) is accepted too. Paths are made absolute
  against the run's directory.
- **Progress:** `dialyzer::Progress::feed` turns the stdout lines into phases: compiling,
  checking PLT, building PLT n of 3 (Erlang, Elixir, deps) with the module count,
  "PLT up to date (cached)", analysing, done with total and skipped counts.
  - A 250 ms ticker reads the new stdout while the run lasts (a lock and a small copy per
    tick).
  - The Problems toolbar and the status bar show it ("Building PLT 2 of 3 · Elixir · 271
    modules").
  - After the run the summary says "PLT built in 3m 40s" or "PLT cached".
- **Explanations** are the `Dialyxir.Warnings.*` moduledocs (ADR 0835). Every Dialyzer
  entry carries the note "Dialyzer infers success typings: a warning means this code can
  never work as written or as its @spec says, but no warning is not a proof that the code
  is correct." It is in the Problems info row, the details pane and the popover.

## Measurements (gated tests on `lint_demo`, `crates/ide-mix/tests/lint.rs`)

| | Elixir 1.20.5 / OTP 29.2 (machine load ≈ 14) | Elixir 1.19.7 / OTP 28 |
|---|---|---|
| First run: PLT build and analysis | 220 s | 64 s |
| Second run (PLT cached) | 4.3 s | 2.0 s |
| Cancel to finished | 0.09 s | 1.05 s |
