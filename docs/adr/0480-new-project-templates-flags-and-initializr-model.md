# 0480 — New Project: three generators, flags read from the installed generator, an Initializr-shaped page

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
The founder asked for "something similar to IntelliJ's Spring Boot builder that mirrors
spring.io". Elixir has no Initializr service: projects come from Mix tasks the user runs
locally (`mix new` from Elixir, `mix phx.new` from the `phx_new` archive, and
`mix igniter.new` from the `igniter_new` archive). Their flags change between releases
(phx_new 1.8 added `--no-agents-md` and `--adapter`; older releases lack them), and the
command the user sees must be exactly the one that runs.

## Research (public behaviour only; no assets or text copied)
- **start.spring.io:** one page. Project metadata on the left (build tool, language,
  version, group, artifact, name, package), dependencies on the right (an Add Dependencies
  search over categorised starters, each with a one-line description), and three actions:
  Generate, Explore (a preview of the generated files before download) and Share (a URL of
  the choices).
- **IntelliJ's Spring Boot / Spring Initializr wizard:** a generator list, then the same
  metadata form, then a dependencies step with categories and a search box, then Create; it
  calls the Initializr service and opens the result.
- **Elixir analogues:** `mix phx.new --help` lists its options; Igniter's `mix igniter.new
  --install a,b --with phx.new` creates a project and runs each package's installer (Ash's
  "get started" page composes such a command from picked packages).
- **Measured here:** `mix help phx.new` (phx_new 1.8.19) lists 22 flags; `mix help
  igniter.new` (igniter_new 0.5.35) 11. `mix phx.new` prompts to fetch deps unless given
  `--install` or `--no-install`, and checks hex.pm for a newer phx_new unless given
  `--no-version-check`. `igniter.new --with phx.new` passes `--with-args` to phx.new and
  appends `--install` itself; `--yes` answers its prompts; `--no-installer-version-check`
  skips its own hex.pm check; it refuses `--umbrella` with `--with`.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. Our own templates (write the files ourselves) | Fast | Drifts from upstream; every Phoenix release is our work | Full control | Wrong code is ours to support |
| B. A hosted Initializr for Elixir | Network on Create | A service to run and pay for | Like spring.io | Not allowed (no spend), and it is not what Elixir users run |
| C. A hard-coded flag table per generator version | Fast | Breaks silently on a new release | Fine | |
| **D. Run the user's generators; map choices to flags; keep only the flags the installed generator's `mix help` lists** | One `mix help` per generator version, off the UI thread, cached | The project is exactly what `mix phx.new` would make | One page like start.spring.io | Stays current by itself |

## Decision
- Templates: **Phoenix** (`mix phx.new`, or `mix igniter.new --with phx.new` when an
  Igniter installer is picked, ADR 0482) and **Elixir** (`mix new`, `--sup`, `--umbrella`,
  or `mix igniter.new` with `--sup` when installers are picked).
- Phoenix options and their flags: database `--database postgres|mysql|mssql|sqlite3` or
  `--no-ecto`, `--no-html`, `--no-live`, `--no-tailwind`, `--no-esbuild`, `--no-mailer`,
  `--no-dashboard`, `--no-gettext`, `--binary-id`, `--no-agents-md`, `--adapter cowboy`,
  `--umbrella`, `--module` when the module is not the camelized name. Defaults are the
  generator's, so an untouched form adds no option flags.
- Always: `--no-install` for phx.new (dependencies are fetched in the new project through
  the job queue, ADR 0485), `--no-version-check` / `--no-installer-version-check` (no
  network check inside a run the user did not ask to go online), `--yes` for igniter.new.
- `Supported` holds the flags the installed generator's `mix help <task>` lists. A choice
  whose flag is not listed is greyed in the form, and a flag the plan needs but the
  generator lacks is left out and shown under the commands ("Left out …"). Tested
  generator versions: phx_new 1.8.19, igniter_new 0.5.35 (`ArchiveName::tested_version`).
- The page follows start.spring.io's shape: template and project on the left, packages
  (search plus curated groups) on the right, and Preview, the Explore equivalent, below the
  packages: the exact command(s) and the predicted file tree (ADR 0484). Share is left out
  (no hosted state).
- The core (`ide_mix::new_project`: spec, plan, names, archives, tree, staging, runner) has
  no UI; the view is `crates/ide-ui/src/new_project/`.

## Consequences
- A new phx_new release with new flags works on the day; removed flags drop out with a
  visible note. New options need a row in the form (one line each).
- Staying current: the Toolchain section offers an **Update** to the newest generator on
  hex.pm when one is newer (an optional prerequisite, ADR 0483).
