# 0876 — A line only macro-generated code holds is reported as `generated`, at the call site

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0570, 0575, 0870, 0875

## Context
`use ShopWeb, :controller` on line 2 defines `action/2` and `call/2`; a router's `get`
defines `__match_route__` clauses; their code carries the macro call's line. A breakpoint
there stops in code the user did not write, and the gutter said nothing about it. Frames
already say when their function was macro-defined (ADR 0575's `generated` on `Frame`); the
breakpoint did not. Code a macro quoted with `location: :keep` carries the macro's own file
(a `-file` attribute in the forms) and is not this file's lines at all.

## Decision
- **Breakpoint `generated => #{macro, line}`** when every function that holds the resolved
  line was defined by one macro (the analysis' `generated` map, ADR 0570): verified or
  moved breakpoints only. The line table's entries carry the same key (ADR 0875).
- **Call site.** Elixir already gives that code the call's line; the flag names the macro
  (`Elixir.Phoenix.Controller.Pipeline` for line 2 of the controller).
- **`location: :keep` code** keeps its lines and is not rewritten by the line pass: its
  lines are the macro's file, which the user may not have open, and the stops there
  already show the macro's file in the frame (ADR 0575). Mapping them to the call site
  would make one source line hold two files' code; left for a later ticket.
- **UI**: the breakpoint's tooltip adds "In code the `Phoenix.Controller.Pipeline` macro
  generated, called on line 2".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A flag on the breakpoint and the line table (chosen)** | A map lookup at resolve | The user knows why the stop is in `action/2` | One tooltip line | — |
| B. Refuse breakpoints on generated-only lines | — | `use` and router lines could not be debugged | — | Users break on routes on purpose |
| C. Rewrite `location: :keep` code to the call line | — | Two files' code on one line | — | Frames' file and line disagree |

## Consequences
- `lines_elixir.rs`: the controller's table has `(2, Elixir.Phoenix.Controller.Pipeline)`
  as its only generated line, and the breakpoint on line 2 reports it.

## How to overrule
Drop the `generated` key in `iridis_dbg:resolve_one/6`.
