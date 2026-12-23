# 0693 — Errors are recognised by exception module first, then by stable phrases, tested against captured 1.19 and 1.20 output

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0694, 0695

## Context
The ticket lists errors that each need a plain-language explanation:
FunctionClauseError, MatchError, UndefinedFunctionError, missing `end`, KeyError, a
pinned-variable mismatch, and an undefined module or alias. They must be "tested on real
Elixir 1.19 and 1.20 output".

## Research
- **Runtime errors.** The ExUnit formatter already sends the exception module
  (`inspect(reason.__struct__)`) and `Exception.message/1` as data.
- **Compiler and Expert diagnostics** carry only text. Their key phrases are the same in
  1.19.7 and 1.20.5: "missing terminator: end", "is undefined or private",
  "(module X is not available", "undefined variable ^x", "cannot expand struct".
- **A pin mismatch** is a `MatchError` or `CaseClauseError` whose code has a `^`. In
  an assertion, ExUnit's message also says "The following variables were pinned".

## Decision
1. **`ide_mix::explain::explain(&Report)`.** A `Report` is either a `Diagnostic`
   (message) or an `Exception` (module, message, and the code when known).
   - Exceptions match on the module first, and use the code to tell a pin apart.
   - Diagnostics match on phrases found anywhere in the message, so a
     `** (TokenMissingError)` header or snippet makes no difference.
2. **Fixtures.** `crates/ide-mix/tests/explain/capture.exs` produces each error:
   - compiler errors with `Kernel.ParallelCompiler.compile(return_diagnostics: true)`;
   - runtime errors with `try`;
   - assertions with ExUnit.

   Its output is stored as `elixir-1.19.7.txt` (OTP 28) and `elixir-1.20.5.txt` (OTP 29,
   with Phoenix 1.8.19, from inside a learning project via `MIX_ENV=test mix run`). Each
   header records how the file was made.
3. **Tests.**
   - `every_captured_error_is_explained` checks every record against an expectation:
     topic, required words, and any fix.
   - The gated `fixtures_are_what_elixir_says` captures again with each installed
     toolchain and compares, ignoring stack lines and the protocol's "implemented for"
     list, which depends on consolidation.

## Alternatives considered
- **Regexes per message.** Rejected: brittle across versions and slower to read. Plain
  substring search is enough.
- **Asking the language server.** Rejected: Expert has no explanation feature, and its
  diagnostic text is the compiler's anyway.
- **Hand-written sample messages.** Rejected: the ticket requires real output.
