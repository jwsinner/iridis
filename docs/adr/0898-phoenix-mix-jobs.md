# 0898 — `mix phx.routes` and the Ecto tasks: user jobs through the queue, only on a user action, `MIX_ENV=dev`, nothing untrusted

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0170, 0831, 0899, 0900, 0901

## Context
Routes are confirmed by `mix phx.routes` in trusted projects. Migration status comes from
`mix ecto.migrations`, and migrate and rollback are offered for dev only. G9: an
untrusted project runs nothing.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Run them automatically on every change | a VM and compile per change | — | — | competes with tests; surprising database access |
| B. User jobs (`Origin::User`) through the C-05 queue, started by a user action, `MIX_ENV=dev`, listed in the RUN dock; output parsed off the UI thread | one VM per action | the same commands as a terminal; queued behind a running build | live status in the view | — |
| C. A long-lived project VM | fastest | a custom runner inside the user's project | — | G9, lifecycle |

## Decision
B. `ide_mix::phoenix`:

- `routes_request(root, dir)`: `mix phx.routes` in the router's Mix project.
- `MigrationCommand::{Status, Migrate, RollbackOne}`: `mix ecto.migrations`,
  `mix ecto.migrate`, `mix ecto.rollback --step 1`, always with `MIX_ENV=dev`. `display()`
  gives the exact command shown before it runs.
- Parsers: `parse_routes` (skips `Compiling…` and warnings; handles the helper column and
  socket rows), `parse_migrations` (per repo, `up`/`down`, `** FILE NOT FOUND **`), and
  `migrations_failure` (plain words for a database that is unreachable or missing, wrong
  credentials, or no repo configured).
- Submission goes through `mix_context()`. An untrusted folder has no `TrustedProject`
  token, so nothing can be submitted. The view shows "Restricted Mode: read from the
  source only." with Trust Folder….
- The one automatic run: opening the Migrations tab in a trusted project with `ecto_sql`
  runs `Status` once per folder, because the tab is useless without it and the command
  changes nothing. Everything else is a click or a command.

## Consequences
- Every run is visible in the RUN dock and cancellable there.
- Generate is the existing generator flow (`mix ecto.gen.migration` through the C-17
  dialog, with its own preview), not a new path.
