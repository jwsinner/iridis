# 0907 — Gated tests against real Phoenix, Ecto and Postgres; protected-file proposals

**Status:** accepted. Lead note (2026-12-23, C-23 merge): the two proposed budgets (`framework.build`, `framework.rebuild` on `phoenix-with-deps`) are not applied yet, because no perf step produces them. A budget nothing measures would only look like a guarantee. They go in during the hardening window with an xtask perf step that runs `framework_report`, and are added to the fixture's budgets list in the manifest at the same time.
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0892, 0897, 0899, 0901

## Context
The acceptance asks for routes that match `mix phx.routes`, `~p` and component navigation
that work, migration status that matches `mix ecto.migrations`, and a rollback that works
with a confirmation. The checks must run offline (`HEX_OFFLINE=1`, local Hex cache, never
hex.pm) and on Elixir 1.19.7 and 1.20.5. Postgres must be a throwaway container, never a
shared or system database.

## Decision
- **Ungated** (`ide-index/tests/framework_rules.rs`, `ide-mix/tests/phoenix_static.rs`): the
  rules from source text. These cover router scopes, aliases, nested resources, dev-only
  and macro rows, components including `attr.(…)`, HEEx checks (inner_block, required,
  globals, spread, slot attrs), completion contexts, tag ranges, verified-route matching,
  schemas with implied foreign keys, migrations per table, and the Mix output parsers and
  comparison.
- **Gated** (`ide-mix/tests/phoenix_ecto.rs`, `#[ignore]`, `IRIDIS_ELIXIR_TESTS=1`):
  1. Build a project from `fixtures/phoenix`, the C-23 overlay in
     `ide-index/tests/framework/` (a nested-resources router, LiveViews, components,
     schemas and migrations) and a file of bad component calls. `ecto_sql`, `postgrex` and
     `db_connection` come from the phoenix-with-deps fixture (`IRIDIS_FIXTURES_DIR`).
  2. Run `deps.get` offline and `compile`.
  3. The compiler's Phoenix component warnings, outside `deps/`, must equal
     `check_heex` over every project file as a set (at least 7).
  4. `mix phx.routes` must agree with the static rows (all matched, plus the dev-excluded
     ones).
  5. With `IRIDIS_C23_PG=host:port:user:password`, run `ecto.create` on a per-process
     database and `ecto.migrate --step 2`. The status must be `[up, up, down]` with
     versions equal to the static files. `RollbackOne` must give `[up, down, down]`,
     `Migrate` all up. Then `ecto.drop`.
- **Results:** passed on Elixir 1.20.5 / OTP 29.2 (21.6 s) and 1.19.7 / OTP 28.5.0.10
  (22.8 s), with Postgres in a `c23-pg` container on a non-default port, removed
  afterwards.

## Proposals for the lead (protected files, not edited)
A framework build budget, once a producer for the metric exists (an xtask perf step
running `framework_report` on phoenix-with-deps):

```toml
[[budget]]
metric = "framework.build"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 100.0
# Cold FrameworkFacts::build (ADR 0890), release, 4 threads. Measured median 39.5 ms.

[[budget]]
metric = "framework.rebuild"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 10.0
# Nothing changed: stat and reuse only. Measured median 4.0 ms.
```

No `fixtures/manifest.toml` change is needed: the overlay is test data under
`crates/ide-index/tests/framework/` and the gated test assembles it over `fixtures/phoenix`.

## Consequences
- The gated test needs Docker or a local Postgres only for the database steps. Without
  `IRIDIS_C23_PG` they are skipped and reported.
