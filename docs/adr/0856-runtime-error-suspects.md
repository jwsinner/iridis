# 0856 — Runtime errors: the first project frame, and the help per exception

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0850, 0857, 0858, 0859

## Context
For runtime errors the ticket asks for the top project frame as the suspect, and per
exception: FunctionClauseError (the call site, the clause comparison, a stub clause, go to
the caller); MatchError / CaseClauseError / WithClauseError (the value against the
pattern, a clause, the `case` rewrite); KeyError (the nearest key, a missing assign);
UndefinedFunctionError (alias or dependency, the arities, Make Public);
Protocol.UndefinedError for `nil` (a guard or `nil` clause); Ecto (`get` with a `nil`
branch, run pending migrations, is Postgres reachable, show the Repo config).

## Decision
- **Suspect:** the first frame D-03 classifies as the project's, **certain** ("the first
  frame of the stack in your code").
- **Tail calls** hide frames: the stack goes from `Enum.sum/1` straight to a project
  line that does not call it. Then, if that line calls project functions (the index
  knows their files) and exactly one of their bodies calls the library function, that body
  line is the suspect, **likely** ("a tail call hid the frame").
- **FunctionClauseError:** the suspect is the call site, the next project frame after the
  function's own: certain when the line calls the function by name, likely otherwise.
  Arguments from Elixir's blame or the first frame (Logger's form, ADR 0851). Fixes: "Add a
  clause of `f/n` for these arguments" (a stub after the last clause that raises until
  its body is written, its patterns the arguments' shapes: literal atoms, `nil`, a tuple's tag, a struct's name, else a
  variable; likely) and Go to the clauses or the caller. Comparison: ADRs 0857, 0858.
- **MatchError:** the `=` on the suspect line, the value against the left side; for
  `{:ok, x} = call` that got `{:error, _}`, "Handle `{:error, reason}` with `case`".
  **CaseClauseError:** "Add a clause for `value`" in the `case` the scan finds.
  **WithClauseError:** the value against the `with`'s `else` clauses.
- **KeyError:** the keys present; the nearest key (Elixir 1.20's own "did you mean" is
  certain; edit distance is likely).
- **UndefinedFunctionError:** a module that is not available gets the alias and
  dependency fixes of ADR 0855; a function that does not exist lists the arities that do
  and Go to them; a `defp` called from outside gets "Make `f/n` public".
- **Protocol.UndefinedError for `nil`:** the call on the line that got `nil`, and "Use
  `arg || default` for nil" for `Enumerable` (`[]`, the first argument of an `Enum.` call)
  and `String.Chars` (`""`, the interpolated value); likely. A guard or `nil` clause is
  not generated (ADR 0867).
- **Ecto:** `NoResultsError` → "Use `get` and handle `nil`" (`get!`/`get_by!`/`one!` on
  the line); `undefined_table`/`undefined_column` or "relation … does not exist" → Run
  Pending Migrations (trusted folders); a refused connection → the host and port, a
  300 ms TCP connect to say whether anything answers now (no data is sent), and Show the
  Repo Configuration (the `config … Repo` line of `config/dev.exs`, `runtime.exs` or
  `config.exs`).

## Consequences
- The FunctionClauseError, MatchError, CaseClauseError, KeyError, UndefinedFunctionError
  and Protocol.UndefinedError fixes are checked on real output (ADR 0864). Ecto's and
  `WithClauseError`'s are unit-tested on Postgrex's and Ecto's message formats only: the
  fixtures have no database to fail against. A missing LiveView assign is not offered
  (ADR 0867).
