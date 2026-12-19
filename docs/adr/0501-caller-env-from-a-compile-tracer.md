# 0501 — The caller's real `__ENV__` comes from compiling its module with a tracer

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18 agent · **Tickets:** C-18

## Context
A macro's expansion depends on the caller's environment: its module, aliases, imports,
requires, the functions and macros defined above the call, module attributes, and what
earlier `use` calls injected (`use Phoenix.Controller` imports `Plug.Conn`; `use
Ecto.Schema` makes `field/3` available inside `schema`). Expanding with a guessed env gives
wrong answers exactly where macros are hardest to read.

What the existing tools do:
- **ElixirLS** has an `expandMacro` command (VS Code "Expand Macro" on a selection). It
  builds an environment from ElixirSense's buffer metadata (the module, aliases, imports
  and requires it finds by parsing the file up to the line) and returns `expand_once`,
  `expand`, `expand_partial` and `expand_all` of the selected text, in the language
  server's own VM. The env is reconstructed, not the compiler's: requires and imports that a
  `use` injects, local macros, and anything decided at compile time are approximated, and
  the selection must be a complete expression.
- **Expert** 0.2.6 has no macro expansion command (its `initialize` result lists no
  execute commands).
- IEx users call `Macro.expand_once(quote(do: …), __ENV__)` by hand, with IEx's env.

## Decision
- The caller's file is parsed with columns and token metadata; the candidates are the calls
  whose range contains the cursor (outermost to innermost). The preferred one is the
  innermost whose name the cursor is on, else the innermost. A Kernel macro (`def`,
  `defmodule`, `if` …, `use` excepted) is chosen only with the cursor on its name: a blank
  line inside a module is "no macro here", not `defmodule`.
- Its `defmodule` forms are compiled with `Code.eval_quoted_with_env` and a per-call tracer
  (`env.tracers`, not the global option). The compiler reports `:remote_macro`,
  `:imported_macro` and `:local_macro` events with the call's meta and the **real env at
  that point**. When the event's `{line, column}` is the chosen call's, the tracer expands
  right there, while the module is still open, with that env (tracers removed, or the
  expansion re-enters the tracer).
- Enclosing non-Kernel macro calls seen on the way are kept as a fallback (the cursor in a
  `schema` body but not on a macro expands the `schema` call).
- Compilation continues until an event is past the call's end line, so errors in the
  generated code that the compiler finds right after the call are reported; then the compile
  is abandoned with a throw (the module is never completed or loaded). Events with `:keep`
  or `:file` meta (code generated elsewhere) do not count as "past".
- **Levels.** The root call is expanded with `expand_once`; deeper levels walk the result
  and expand outermost macro calls one level at a time, threading `alias`/`import`/
  `require` through blocks (`Macro.Env.define_*`) so later calls resolve like the compiler
  would. Auto mode expands the macro's own layers (calls into the same module; for `use
  Foo`, `Foo`'s); Steps(n) expands n levels of every non-Kernel macro; Full expands until
  nothing changes (16 levels at most). `more` says whether another level would change it.
- **Errors** are collected with `Code.with_diagnostics`. When a macro raises, Elixir
  replaces its frame with an "expanding macro" frame pointing at the caller; the expander
  then calls the macro's `MACRO-name` function directly once more to get the real file and
  line inside the macro. Invalid returned ASTs are caught with `Macro.validate/1`.

## Consequences
- The expansion is what the compiler would produce at that point, including what earlier
  `use` calls injected; this is the ticket's acceptance (`use ShopWeb, :controller`, the
  Ecto schema's fields).
- The caller's module is compiled up to the call for every request: ~10 ms for the
  fixtures' modules (`caller_us`), more for very large modules. Acceptable within the budget
  (ADR 0504); a cache of the env per module is a possible follow-up.
- Code at the top level of a script (`.exs` outside modules) is never run, so calls there
  are not expandable (ExUnit test files are modules and work).
