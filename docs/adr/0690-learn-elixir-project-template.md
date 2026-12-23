# 0690 — "Learn Elixir in Iridis" is a New Project template written from embedded files, offline, with the Phoenix exercise opt-in

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0691, 0692, 0699; the New Project wizard (C-16)

## Context
N-01 asks for a guided sample project in the New Project wizard for people new to
Elixir. The alpha tester is a Neovim user who has not written Elixir before. The
project must work with no network (tests never contact hex.pm), and only the Phoenix
exercise may need packages.

## Research
- The wizard already stages a project in `.iridis-new-<folder>-<id>/w/<folder>`, then
  renames it into place (`ide_mix::new_project::stage`). A failed write leaves nothing.
- `mix new` needs a working Elixir and adds files the exercises would then replace.
  Running it and patching the output means the result depends on the Elixir version.
- The local Hex cache (`~/.hex/packages/hexpm`) has Phoenix 1.8.19 and Plug 1.20.6.
  An offline `mix deps.get` with no lock picks Plug 1.21.0, which is not cached, so
  it fails. With a pinned lock (as `fixtures/phoenix/mix.lock` has) it works offline.
- New projects from the wizard are trusted on creation (`workspace_glue.rs`, G9).

## Decision
1. **Embedded templates.** `crates/ide-mix/templates/learn/` holds the project's files.
   They are `include_str!`'d into `ide_mix::new_project::learn::FILES` and renamed to the
   user's app and module names. The project is written through the same `Staging` as
   every other template. No Elixir runs to create it.
2. **Phoenix is a checkbox** ("Phoenix route exercise"). It is on by default when Hex
   and rebar are installed. With it on, `mix.exs` gets `{:phoenix, "~> 1.8"}` and
   `config/config.exs`, the eighth exercise is written, and the wizard runs
   `mix deps.get` after creating the project, as it does for other templates with
   packages. With it off, the project has no dependencies.
3. **A card below the generators** ("New to Elixir?" badge) picks the template. The
   preview lists the steps, the exercises and the file tree.
4. **After creation** the wizard trusts the folder like any wizard project, opens it,
   and opens `README.md` and the first exercise's file.

## Alternatives considered
- **`mix new` plus patches.** Rejected: it is slower (a VM start) and its output
  depends on the Elixir version.
- **A git repository to clone.** Rejected: it needs the network, and the files would
  live outside this repo's review.
- **Phoenix always on.** Rejected: it needs packages. Without a Hex cache, the first
  experience would be a failed fetch.

## Consequences
- The template changes with the repo and is covered by unit tests (the catalog and the
  files agree) and by the gated Elixir test (ADR 0691).
