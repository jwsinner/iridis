# 0896 — Verified routes: a byte scan for `~p` in every source and template, matched to routes by segment score

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0890, 0893

## Context
`~p"/path"` should go to its route, and from a route you should find its verified-route
uses. `~p` appears in `.ex` code, inside `~H` and in `.heex` attributes, often with
interpolation (`~p"/products/#{p}"`) and query strings.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Find uses through the tree (sigil nodes) | a parse of every source file | misses `.heex` (not Elixir) | — | — |
| B. A byte scan (memchr for `~p`) of every project `.ex`, `.exs` and `.heex` file; match written paths to route paths by segments | memchr over bytes; no parse | one mechanism for code and templates | REFERENCES shows the uses | a `~p` in a comment or string is found too (harmless for navigation) |
| C. Expert's references | — | Expert does not link `~p` to routes | — | — |

## Decision
B.

- `verified::scan` finds every `~p` sigil with any delimiter (`"`, `'`, `"""`, `(`, `[`,
  `{`, `<`, `|`, `/`), honouring `\` escapes and `#{…}` (which may contain the delimiter).
- `match_score(written, route)`: segments must line up. A literal segment must equal a
  literal route segment, or fill a `:param`. An interpolated segment fills only a
  parameter. The query string is ignored. Literal matches count more, so
  `~p"/products/new"` prefers `/products/new` over `/products/:id`. Ties are kept.
- Go to definition on a `~p` opens the best route's line in the router. Find Uses on a
  route lists in REFERENCES every use whose best match includes that path.

## Consequences
- Uses are re-scanned only for changed files (ADR 0890).
- A path built at runtime outside a sigil is not a verified route and is not found, which
  is the definition.
