# 0872 — Clause heads are breakable through a dropped marker at the head line

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0653, 0870, 0873

## Context
A user breaks on `{:error, reason} ->` to stop when that branch is taken. `sys_coverage`
only puts lines before body expressions, so a clause whose body starts on the next line
had no stop on its head, and a breakpoint there moved into whichever clause came next.
Elixir compiles `case`, `cond`, `with`, `receive`, `try`, `if` and `fn` clauses to Erlang
`case`/`receive`/`try`/`fun` clauses (with `else` a generated `fun` on 1.19 and 1.20);
`if` is a `case` on the condition with generated `false`/`nil`/`true` clauses.

## Decision
- **Marker.** A clause (not `generated`) whose first body line is after its head line gets
  `ok` (an atom annotated `generated` at the head line) as its first body expression. The
  compiler drops the atom and keeps the `debug_line`, so the stop is at the head line, in
  the clause, after its pattern matched: the clause's variables are bound.
- **Head line** is the clause's annotation, or its patterns' first position when that is
  later: on 1.20 the clauses of a `with … else` carry the `with`'s position.
- **`fn` clauses** get the marker only when the head is on a later line than the `fn`:
  a one-line `fn x -> … end` is already that line's code, and a marker would make a
  breakpoint stop twice on it (DBG-13's double stop, ADR 0653).
- **`if`/`else`**: the generated clauses get no marker; their literal bodies (`:pos`,
  `:neg`) get their source lines (ADR 0873), so `else`'s body is breakable.
- **`x =` above a branch.** `kind =` followed by `case …`, `cond do`, `if …` or `receive`
  on the next line: when the pattern is a variable (a bind cannot fail) the match takes the
  branch's position, so the statement stops once, on the line where the work starts (a
  breakpoint on the `=` line moves there); another pattern keeps its line (a MatchError
  names it) and the branch is wrapped to get its own.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Dropped marker at the head line (chosen)** | Nothing at run time (no instruction but the `debug_line`) | Stops when the clause is taken, with its bindings | — | None: the atom is never evaluated |
| B. A breakpoint on a head means the clause's first body line | Same | The stop's line differs from the breakpoint's; DBG-04 already does this as "moved" | Gutter shows a moved mark | Users read it as broken |
| C. Guard instrumentation (`when` that calls the debugger) | A call per clause tried | Stops even when the clause does not match | — | Changes guards (not allowed in guards) |

## Consequences
- `lines_elixir.rs` checks heads in `case` (167), `cond` (179), `if … else` (187) and
  `with … else` (194): each stops only for an argument that takes it.
- Stepping goes through head lines (one stop more per multi-line clause taken); DBG-04's
  stepping scenarios list the new stops.
- `kind =` on its own line is no longer a stop when the next line is its `case`; the stop
  is that line.

## How to overrule
Return `Body2` unchanged in `clause/3` of `iridis_dbg_lines`.
