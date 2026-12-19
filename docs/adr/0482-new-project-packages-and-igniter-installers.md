# 0482 — New Project: packages from Hex search; Igniter installers when a package has one, else a plain dependency

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
Spring Initializr's dependencies are the heart of it. For Elixir the equivalent is picking
Hex packages. Some packages ship an Igniter installer (`mix igniter.install oban` adds the
dependency, its config, the supervision-tree child and a migration); most do not.

## Research
- Hex's release API lists each release's requirements. Packages with installers depend on
  `igniter` (optional): measured on hex.pm, `oban` 2.24.3 and `ash_postgres` do; `req`
  and `phoenix_test` do not. That is one HTTP request per picked package and no download.
- Alternatives for detection: download the tarball and look for
  `lib/mix/tasks/<pkg>.install.ex` (a download per package), or keep a hard-coded list
  (goes stale).
- `mix igniter.new --install a,b` adds the packages and runs their installers in the new
  project (deps.get, compile, then each installer, then `git init` and a commit).
- Iridis already has a Hex search client (C-11) and a dependency planner that edits
  `mix.exs` (C-12).

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Every package through `igniter.new --install` | A compile even for plain deps | Packages without installers just get added | — |
| B. Every package as a plain dependency | Fast | No configuration done for packages that could do it | — |
| **C. Installer packages through igniter.new (when the user keeps "Run Igniter installers" on); the rest added by the planner** | Plain deps cost nothing extra | Each package gets its best path; the preview shows which | A badge says "Igniter installer" |

## Decision
- Search reuses `hex_ui::client()` (debounced, 12 results, on a worker); with an empty
  query a curated catalog shows four groups (background jobs and data; HTTP and APIs;
  testing; code quality) with one-line descriptions. Test and lint tools are added with
  `only: [:dev, :test]` / `only: :test` and `runtime: false` where that is their
  documented setup.
- Picking a package asks Hex (off-thread) for its latest version, the default requirement
  (`~> x.y`) and whether its release requires `igniter`. The result is cached per wizard.
- With installer packages and the checkbox on, the plan becomes `mix igniter.new …
  --install <pkgs>` (Phoenix: `--with phx.new --with-args="…"`). Other packages are added to
  `mix.exs` by `ide_hex::planner::add_all` in the staging folder before the move, shown as
  their exact tuples in the preview, and fetched after open (ADR 0485).
- An umbrella's root has no deps: packages are disabled there with a note.

## Consequences
igniter.new needs the `igniter_new` archive (a prerequisite, ADR 0483) and the network
(it fetches deps), which the preview states before Create.
