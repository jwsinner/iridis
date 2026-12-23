# 0895 — Ecto rules: schemas with implied fields, and migrations as table operations linked back to schemas

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0890, 0901

## Context
The schema browser lists fields, associations and embeds, with links to changesets and to
migrations. It must work untrusted, so it is read from source.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. `__schema__/1` from the VM | exact | trusted and compiled only | — | G9 |
| B. Static rules over `schema`/`embedded_schema` blocks and migration `change`/`up`/`down` bodies; link a schema to migrations by table name | one parse per file | untrusted, instant | written and implied fields told apart | table names built at runtime (`"#{prefix}_x"`) are not followed |
| C. Also parse the database's structure | needs a connection | — | — | out of scope (dev DB is not the source of truth) |

## Decision
B.

- **Schema:** `schema "table"` or `embedded_schema`, `@primary_key` as written, fields
  (name, type and options as written), associations (`belongs_to`, `has_one`, `has_many`,
  `many_to_many`, with the related module alias-expanded), and embeds (`embeds_one` and
  `embeds_many`; inline embeds become `Parent.Name`).
- **Implied fields** are listed and marked: the `belongs_to` foreign key (named
  `<name>_id` or `foreign_key:`, typed by `@foreign_key_type`, default `:id`, as Ecto
  does, not the primary key's type) and `timestamps()` (`inserted_at`, `updated_at`).
- **Changesets:** functions of the schema module whose name contains `changeset`.
- **Migrations:** the file's version and name from `priv/<repo>/migrations/<version>_<name>.exs`,
  and per table the operations it writes (`create`, `create_if_not_exists`, `alter`,
  `drop`, `drop_if_exists`, `rename`, `index`, `execute`).
  `FrameworkFacts::migrations_for_table` links a schema to them.

## Consequences
- The schema detail shows "Migrations" grouped per migration with its operations joined
  (`alter, index`).
- Raw SQL in `execute` is listed as an operation without a table.
