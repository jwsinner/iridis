# 1128 — A failed Dialyzer run reports Dialyzer's own reason, with the way out for a PLT folder it cannot write

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (ELS-10) · **Related:** ADRs 0833, 1121

## Context
ElixirLS users hit "Unable to build dialyzer PLT" when the PLT location could not be written
(elixir-ls #887). An experiment with Dialyxir 1.4 on OTP 29.2 and Elixir 1.20.5, with the
project's `priv/plts` made read-only, gave on stderr:

```
:dialyzer.run error:     The PLT file priv/plts/dialyxir_erlang-29.2.plt is not writable
** (Mix) Could not open priv/plts/dialyxir_erlang-29.2.plt: no such file or directory
```

Iridis showed the last line ("Could not open …: no such file or directory"), which points
the wrong way. The run failed in 3.8 s, before any build work, so no time is lost.
Dialyxir puts core PLTs under `plt_core_path` (default `MIX_HOME`, which ADR 1121 now sets
per asdf version) and names them by OTP and Elixir version. A stale PLT after an OTP change
is therefore never reused: a new name is built.

## Decision
`lint::dialyzer::failure(stderr)` takes the text after `:dialyzer.run error:` when there is
one. For "is not writable" it adds: "Make that folder writable, or point `plt_core_path` and
`plt_local_path` in the project's `dialyzer:` options at one that is." Problems shows it in
place of the last line. Nothing else changes: Iridis never moves a project's PLTs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Dialyzer's reason, plus the way out** | Free | The real cause and the fix | — | A Dialyzer wording change falls back to the last line |
| B. Redirect PLTs to Iridis's cache | — | Works without the user's help | — | Differs from the command line and CI; two PLT copies |
| C. Last line (main) | — | Points at a missing file | — | — |

## Tests
`crates/ide-mix/src/lint/tests.rs::an_unwritable_plt_folder_is_the_reason_given` (the
captured stderr) and the gated
`crates/ide-mix/tests/lint.rs::an_unwritable_plt_folder_fails_fast_with_the_reason` (3.5 s).

## Not done
Two projects building the same core PLT in one `MIX_HOME` at the same moment: Dialyzer
writes the file in place, so one may read the other's half-written PLT. That is an
upstream matter (Dialyxir or OTP's dialyzer writing to a temp file and renaming it).
