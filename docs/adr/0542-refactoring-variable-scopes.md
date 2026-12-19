# 0542 — Variable rename and inline: scopes resolved by Elixir's binding rules; a rebinding is the same variable

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-19, under spec §13.0 · **Tickets:** C-19

## Context
Renaming a variable "within its scope" needs to know which occurrences are the same
variable. Elixir allows rebinding (`x = x + 1`), pins (`^x`), clause scopes (`fn`, `case`,
`receive`, `with … else`, `rescue`) and blocks whose bindings do not leak.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Every occurrence of the name in the enclosing `def` | Trivial | Wrong across `fn` clauses and `case` branches that reuse a name | — |
| B. Each rebinding is a new variable (SSA style) | Same | Renaming `acc` would rename only one link of `acc = f(acc)` chains, which nobody wants | — |
| **C. The compiler's rules, with a rebinding kept as the same variable (as IntelliJ does)** | One pass over one file (3.4 ms on hexpm's `organizations.ex`) | Renames what the user means; the name moves together through rebinding chains | — |

## Decision
`scope.rs` applies the compiler's rules:
- A clause (a `def` head, or a `fn`/`case`/`receive`/`with … else`/`rescue` clause) binds
  the variables of its pattern for its guard and body. `=` and `<-` bind their left side.
- A binding takes effect after the match it is in: `x = x + 1` reads the old `x`.
- Blocks (`do … end` of `if`, `case`, `for` and the rest, and `quote`) and clauses are
  scopes: what they bind stays inside.
- A pinned `^x` is a use. A default `x \\ 1`, a guard, a `cond` condition and a
  `receive … after` timeout are expressions, not patterns.

Each use resolves to the latest binding of its name in effect, innermost scope first. Two
occurrences are the same variable when they are bindings of one scope or uses resolving to
those bindings.

Renaming refuses a name that is already a variable where the renamed one is in scope
(capture). Inline Variable needs exactly one binding by `x = expr`, and the expression's
variables must mean the same at every use. When the value is used more than once, it warns
that the expression will be evaluated each time.

## Consequences
A variable never crosses files, so the plan reads one file and needs no index (5.0 ms from
request to preview on hexpm). Selecting a binding or a use renames the same set.
