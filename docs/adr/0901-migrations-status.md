# 0901 — The migrations panel: files from source, status from `mix ecto.migrations`, merged per version

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0895, 0898, 0900

## Context
The migrations panel shows status from `mix ecto.migrations`. It must also be useful
untrusted (the migration files and what they do are in the source), and say plainly why
the status is missing when the database is not reachable.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Mix's output only | — | an empty panel untrusted or with the DB down | — | — |
| B. Rows from the files (version, name, tables and operations), with the state column from the last `mix ecto.migrations`; rows Mix knows and no file has are added | — | the panel is useful before Mix, and status shows as soon as it is read | up, down, no file and unknown badges; failure reasons in plain words | — |

## Decision
B.

- Rows are built off the UI thread (ADR 0904) by version. Each row has the version shown
  as a date, the name, the changes (tables and operations) and a link to the file. Its
  state badge is **up**, **down**, **no file** (Mix knows the version but the file is
  `** FILE NOT FOUND **`) or **unknown** (no status yet). A migrations folder other than
  `priv/repo` gets a repo badge.
- The header shows the status source: "Status not checked yet.", "Status needs Mix: trust
  the folder.", a running line, or the result ("Shop.Repo · 3 migrations, 1 down (mix
  ecto.migrations)"). It also has
  the Refresh Status, New Migration…, Roll Back One… and Migrate… buttons. Migrate shows
  the pending count ("Migrate (1)…").
- Failures use `migrations_failure`'s sentences (ADR 0898). Otherwise the last line of
  the output is shown.

## Consequences
- The gated test shows the status matching `mix ecto.migrations` (versions equal to the
  static files, states `[up, up, down]`), then a rollback (`[up, down, down]`) and a
  migrate (all up) (ADR 0907).
