# 0905 — Where a route row goes: the action from the workspace index, else the module; LiveView to `mount`

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0892, 0902, 0904

## Context
"Clicking a route goes to its action." The router names a module and an action atom.
The definition is in another file, which the framework facts don't parse (controllers
have no markers).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Ask Expert for the definition of `Mod.action` | an LSP request per click; nothing untrusted before Expert starts | — | — | — |
| B. The workspace index's `SymbolTable`, when the rows are built: `members(module, action)` with arity 2 preferred, else the module's `defmodule` | a lookup per row, off the UI thread | instant, untrusted | "Defined in" shows the file and line | a stale target until the rows are rebuilt (they are, on index publish) |

## Decision
B.

- Controller rows go to `action/2`, or another arity, or the module.
- LiveView rows go to `mount`, or the module.
- Forward and socket rows go to `call`, or the module.
- Macro rows have no target. "Route at" goes to the router line instead.

## Consequences
- The detail strip has "Defined in" (target), "Route at" (router line) and "Find Uses"
  (REFERENCES, ADR 0896).
- The O-01 request-entry link from a row did not land (ADR 0909).
