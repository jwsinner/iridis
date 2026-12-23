# 0900 — Migrate and roll back one step from the panel, dev only, each behind a confirmation that shows the exact command

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0515, 0898, 0901

## Context
The ticket asks for migrate, roll back one step and generate, each with a confirmation
that shows the exact command, dev only. ADR 0515 (C-17) made database commands from the
generators' next steps copy-only. That was a different situation: an unreviewed list of
steps printed by a generator.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Copy-only, as ADR 0515 | — | the user pastes into a terminal | — | the ticket asks for running them |
| B. Run them as user jobs after a dialog with the exact command, the directory, what it will do from the last status, and a warning for rollback | — | one click plus one confirm; the output stays in the RUN dock | danger button for rollback, primary for migrate | a click on the wrong project (the dialog names the folder) |
| C. Run without confirmation | — | fastest | — | data loss on a mis-click |

## Decision
B. Both commands are `MigrationCommand`s (ADR 0898), always with `MIX_ENV=dev`.

- **Dialog:** "Roll Back One Migration?" or "Run Pending Migrations?". It says "Iridis
  runs this command in <folder>:" with the command in a monospace box, for example
  `MIX_ENV=dev mix ecto.rollback --step 1`. Below that it says what the command will do,
  from the last status: "It reverts the last migration run on the dev database:
  create_tags (20261202000000)." or the list of pending migrations. Rollback adds a
  warning: "Rolling back can drop tables and columns and the data in them."
- **Buttons:** Cancel, and **Roll Back** (danger) or **Migrate** (primary).
- After a run that succeeded, the status is read again.
- **Generate** opens the existing generator dialog for `mix ecto.gen.migration` (C-17),
  which shows the command and the files before writing.
- Rollback is one step only. `--to` and `--all` are not offered.
- A command runs in the Mix project of the first migration's file (the repo's app in an
  umbrella).

## Consequences
- ADR 0515 stays right for the generators' next steps. The panel is the place where
  database commands run, with this confirmation.
- Nothing runs untrusted: the buttons are disabled with the reason.
