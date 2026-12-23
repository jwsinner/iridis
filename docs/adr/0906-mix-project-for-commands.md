# 0906 — Which Mix project a command runs in: the nearest `mix.exs` above the router or migration file

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0898, 0900

## Context
In an umbrella, `mix phx.routes` must run in the web app (or the umbrella root with a
router argument), and the Ecto tasks run where the repo's app is configured. A single app
has one directory for both.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Always the folder root | — | wrong for umbrellas (`mix phx.routes` at the root needs the router module) | — | — |
| B. `project_dir(root, file)`: the nearest ancestor with a `mix.exs`, up to the root, from the first router file (routes) and the first migration file (Ecto) | — | right for the generated single-app and umbrella layouts | the dialog names the folder | several routers or repos: only the first is used (ADR 0909) |

## Decision
B. The confirmation shows the folder ("the project folder" or `apps/shop`).

## Consequences
- Multi-router and multi-repo projects use the first one for the Mix commands. The static
  views list all of them.
