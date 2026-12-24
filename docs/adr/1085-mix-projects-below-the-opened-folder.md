# 1085 — Mix projects below the opened folder

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch I, under spec §13.0 · **Tickets:** hardening I (ELS-01) · **Related:** ADRs 0082, 0134

## Context
Users often open a repository whose Mix project is not at the top. Examples:
- a monorepo with `services/api/mix.exs`;
- `backend/` beside `frontend/`;
- an umbrella inside `elixir/`.

ElixirLS and Expert users report the same thing for this case: no definitions, no
diagnostics, and a server that says it is ready (catalogue ELS-01;
elixir-lsp/elixir-ls#364 and #1227, expert-lsp/expert#534 and #1024).

On main, Iridis had three problems here:
- It listed only direct subfolders with a `mix.exs` as candidates ("No mix.exs in this
  folder." with "Open backend" links). `services/api` was not found.
- It still started Expert at the folder. As a bare project, Expert knows none of the code
  below it, yet the status bar said "Expert: ready".
- Expert keeps its workspace (`.expert/`) in the folder it starts in, so it wrote into the
  opened folder.

## Decision
- `files::mix_roots_below` finds the Mix projects below the folder. It looks at most three
  levels down and reads at most 2000 folders. It never enters `deps`, `_build`,
  `node_modules`, `target`, `cover`, hidden folders (`.git`, `.expert`, `.elixir_ls`) or
  symbolic links. It does not enter a project it has found, so an umbrella's apps stay
  part of the umbrella. It reads directories only, on the background thread.
- The project view lists the projects it found as "Open services/api" links, with paths
  relative to the folder. A click opens that folder as the project. Expert, the probe, the
  tests and the formatter then all use the right root, under the trust the folder already
  has.
- When the folder has no `mix.exs` but there are Mix projects below it, Expert is not
  started. Its state is Off: "this folder is not a Mix project; open the one inside it
  (Project view)".
- When there is no Mix project anywhere below (a folder of scripts), Expert starts at the
  folder as before, in Expert's bare mode.

## Alternatives considered
- **Switch the window to the one project found on its own.** The file tree, search and
  terminals would then change root without the user asking. The window would also no
  longer show the folder they opened.
- **Run Expert and the model at the sub-root while the window keeps the folder.** Two
  roots would need to be kept apart in every service: tests, the outline, Replace in Files
  and terminals. That is a feature, not hardening.
- **Pick the project that holds the active file.** At open there is often no active file.
  Choosing later would restart Expert as the user moves between files. The links let the
  user choose once.
- **Search the whole tree.** Monorepos with vendored code can be large. Three levels covers
  the layouts reported.

## Consequences
- A project four or more levels down is not offered. The user opens it with Open Folder….
- A folder of scripts beside a Mix project below gets no Expert until the user opens the
  project. Formatting through `mix format` and editing still work.
- Tests:
  - `files::tests::mix_roots_below_a_monorepo` (on main only direct subfolders were found);
  - the label test in `outline` (`Open services/api`).

  Choosing not to start Expert is a three-line branch in the pipeline and has no automated
  test of its own.
