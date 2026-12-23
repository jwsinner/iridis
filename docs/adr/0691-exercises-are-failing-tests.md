# 0691 — Exercises are failing tests over stubs that raise `NotSolvedYet`; reference solutions exist only for tests

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0690, 0692

## Context
"Exercises pass when solved and fail with a helpful message when not." The message
must say what to do and where. Elixir 1.19 and 1.20's type checker must not warn about
the project as written. A beginner reads warnings as errors.

## Research
- A stub that raises inline (`def greet(_), do: raise "todo"`) makes 1.19 and 1.20 warn
  in the tests: "the following pattern will never match", because the function's
  return type is `none()`. A call to a function in another module is not inferred that
  way.
- `reraise/3` with the caller's stacktrace makes the failure point at the stub's line,
  not the helper.
- ExUnit shows `Exception.message/1` first in the failure, and the cockpit shows it too.

## Decision
1. **`LearnElixir.todo!(number, "fun/arity")`.** Each stub calls it. It raises
   `LearnElixir.NotSolvedYet`, which reads: "exercise N (Title) is not solved yet. Write
   fun/arity in FILE, save, and run the test again. Guide: URL". The stacktrace starts at
   the stub. The table of exercises lives in `lib/learn_elixir.ex`.
2. **Hints in the code.** Each module's `@moduledoc` says what to write, gives a hint,
   and links to the guide and the reference.
3. **Reference solutions** are in `crates/ide-mix/templates/learn-solutions/`. Only
   `tests/learn.rs` reads them. The wizard never writes them.
4. **A gated test** (`IRIDIS_ELIXIR_TESTS=1`) runs on Elixir 1.19.7 and 1.20.5. As
   written, every exercise fails with its message, file and guide, and there is no
   warning. With the solutions, every test passes with no warning. The Phoenix variant
   fetches offline (`HEX_OFFLINE=1`, with a lock pinned from `fixtures/phoenix/mix.lock`).

## Alternatives considered
- **`raise` in each stub.** Rejected because of the type checker warnings.
- **`@tag :skip` until the user starts.** Rejected: the progress would not show, and
  skipping hides what to do.
- **Shipping solutions in the project** (in a folder or a branch). Rejected: they are
  too easy to open by accident. The guide links are the help.
