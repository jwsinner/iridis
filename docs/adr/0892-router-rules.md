# 0892 — Phoenix router rules: mirror the macros' expansion statically; unknown macros kept as rows for Mix to settle

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0890, 0899

## Context
The routes explorer must list every route (verb, path, controller or LiveView, action,
pipelines) from source, untrusted, and match `mix phx.routes`. The ticket names `scope`,
`pipe_through`, `resources` (only/except, nesting), `live`, `live_session`, `forward` and
aliases, and says: where unsure, say so and let `mix phx.routes` confirm.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Only `mix phx.routes` | a VM and a compile per refresh | nothing untrusted or before compiling | — | G9 |
| B. Static rules mirroring Phoenix's macros, with a "macro" row for unknown route-like calls and per-row dev evaluation | one parse of the router file | instant, untrusted; honest where unsure | rows say "Library macro" or "Not in dev" | drift with Phoenix versions (gated test compares against real Phoenix) |
| C. Static rules that guess what library macros expand to | — | rows that may be wrong | — | wrong rows look right |

## Decision
B. The router rules follow `Phoenix.Router` and `Phoenix.Router.Resource`:

- **Scopes:** path, alias and keyword forms; nesting; `alias: false`; `host:`. Paths are
  joined and aliases prefixed the way Phoenix does.
- **Pipelines:** `pipe_through` accumulates in a scope and is inherited by nested scopes.
- **Verbs:** `get/post/put/patch/delete/options/head/connect/trace` and `match :*`.
- **`resources`:** Phoenix's action order (index, edit, new, show, create, update (PATCH
  and PUT), delete), `only:`/`except:`, `singleton: true`, `param:`, and nested blocks
  with `:<name>_<param>` member paths.
- **LiveView:** `live` (action atom or none) and `live_session` (a block that adds no path).
- **Other:** `forward` and module-level `alias`.
- **Endpoint sockets:** `socket "/live", Phoenix.LiveView.Socket` gives the `WS`/`GET`/`POST`
  rows that `mix phx.routes` prints for the endpoint.
- **Conditions:** `if`/`unless` on `Mix.env()`, `config_env()` or a
  `Application.compile_env(:app, :key)` flag are evaluated for the dev environment. A
  flag is true when `config/config.exs` or `config/dev.exs` sets `key: true`. A row under a condition the rules can't decide has
  `in_dev: None` and says so.
- **Comprehensions:** `for x <- ["a", "b"]` over literal strings is unrolled.
- **Anything else:** a call whose first argument is a path (`live_dashboard "/dashboard"`)
  becomes a `RouteKind::Macro` row ("Library macro"). The static view knows a route is
  there but not what it expands to. `mix phx.routes` lists the expansion under it
  (ADR 0899).
- A module is a router when it has `use Phoenix.Router` or `use <Web>, :router` (the
  generated shape).

## Consequences
- On the phoenix fixture plus the C-23 overlay, all 28 static rows agree with
  `mix phx.routes` on Elixir 1.19.7 and 1.20.5, and one row is correctly not in dev
  (gated test, ADR 0907).
- Router files are re-read when the dev flags change, even if the file did not.
