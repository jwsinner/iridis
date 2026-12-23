# 0955 — Crash cases for the alpha features: a commit killed in its pre-commit hook, a Credo run killed mid-run; no mid-migrate

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** F-03a, C-09b, C-22, C-23 · **Related:** ADRs 0621, 0951

## Context
F-03a's crash cases (ADR 0621) kill the IDE or one of its children mid-work, restart, and
check the disk, git and the process table. The alpha features start new kinds of child
work: git commands that write the repository, and Mix jobs (Credo, Dialyzer, Phoenix's
`ecto.*`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `mid-commit`: a pre-commit hook that sleeps, the IDE killed while it runs; `mid-credo`: the IDE killed while `mix credo` runs** | ~10 s each | the hook makes the timing deterministic: the kill lands while git holds the index lock | — | — |
| B. Kill git itself mid-commit | — | git's window between lock and rename is microseconds: racy | — | flaky |
| C. `mid-migrate`: kill during `mix ecto.migrate` | — | — | — | the Hex cache has no `ecto_sql`/`postgrex`, so it cannot run offline; `mid-credo` covers killing a Mix job queued through the same job runner |

## Decision
A. The checks:
- **`mid-commit`**:
  - after the kill every owned process is reaped, the hook's `sleep` included;
  - HEAD has not moved, and the staged change is still staged;
  - `.git/index.lock` is noted;
  - after a restart (the hook now quick), CHANGES shows the staged file and Commit makes
    the commit, holding the file.
- **`mid-credo`**:
  - after the kill every owned process is reaped, `mix credo` and its BEAM included;
  - the project is byte-identical (Credo writes nothing);
  - after a restart, Run Credo finds the project's IoInspect issue again.

## Consequences
- In every run of `mid-commit`, git died with the IDE before its lock outlived it.
  `index.lock` was never left behind, so the restart needed no lock cleanup.
- `mid-credo` compiles the project's dependencies (`mix deps.compile`, offline) before
  the first start. Killed during the first Run Credo's dependency compile, Mix left a
  truncated `deps/erlex/src/erlex_parser.erl` (its yecc output), and every later Run
  Credo failed with "could not compile dependency :erlex" until
  `mix deps.compile erlex --force`. That is recorded as an open finding for C-22, and
  the case kills during the check itself.
- Pass counts and times are in `docs/testing/journeys-and-soak.md`.

## How to overrule
Drop the names from `crash::NAMES`.
