# 0486 — New Project: generate in a staging folder beside the target and rename into place; Cancel or failure leaves nothing

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
`mix phx.new` writes files as it goes; killed half-way it leaves a partial project, and
the next try fails with "already exists". `mix new` also evaluates `../../mix.exs` from
the new folder (Mix's umbrella check), so the folder above the project matters.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Generate in place; delete on failure | — | A crash leaves a partial folder | — |
| B. Generate under the system temp dir; copy into place | A copy of every file | Cross-device; a crash mid-copy leaves a partial folder | — |
| **C. `<location>/.iridis-new-<folder>-<id>/w/<folder>`, cwd `w/`; on success one `rename` into `<location>/<folder>`; the staging root removed on drop** | One rename (same filesystem) | Atomic: the folder appears whole or not at all | — |

## Decision
Option C. `Staging` creates the root (unique id), runs the generator with cwd `w/` (so the
only `../../mix.exs` Mix can see is inside our folder), adds plain dependencies there, checks
something was generated, then renames. Dropping `Staging` removes the root (10 retries for
Windows file locks). Cancel stops the process tree (ide-proc `stop` with no grace), then
the drop removes the root. Stale roots older than an hour are swept when the wizard
generates again. The gated test cancels a generator mid-run and fails one, and checks the
location holds exactly what it held before.

## Consequences
A hidden `.iridis-new-…` folder exists beside the target while generating.
