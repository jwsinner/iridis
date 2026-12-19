# 0515 — Generators: next steps from the generator's own output; the routes can be added as part of the change

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
After writing, generators print instructions: add routes to `router.ex`, run
`mix ecto.migrate`, run `mix deps.get` (auth), add a link to a layout. Doing them by hand is
the error-prone part of using generators.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Show the raw output only | — | The user copies by hand | — |
| B. Do every step automatically | — | `ecto.migrate` changes a database; surprising | — |
| **C. Parse the instructions into steps; offer only safe actions; the routes go into the diff** | Parsing on the worker | The common step is one tick, visible before Apply | A numbered list with buttons |

## Decision
- `parse_steps` reads the output after the last `* creating`/`* injecting` line: paragraphs
  become steps, indented blocks their snippets (dedented, `$ ` dropped).
- Actions per step: **Open** a project file it names,
  **Copy** a snippet, **Run** `mix deps.get` (the only task offered as a button, after
  Apply, through the job queue), **Copy** for other commands (they change a database or a
  service; tooltip says so), and **Routes**.
- Routes: when the step is a block of `live`/`get`/`resources` lines for the router,
  "Add them to router.ex (in the diff)" is ticked by default; `add_routes` inserts them at
  the end of the first `pipe_through :browser` (or `:api`) scope with matching indentation,
  through `ChangeSet::with_edit`, so the router edit is in the diff and in the single undo.
  When no such scope is found, or the routes are already there, the box is replaced by
  "Add them by hand" and the Open button.

## Consequences
Tests use the real `phx.gen.live` and `phx.gen.auth` outputs and a router sample. The gated
live test applies with the routes and checks the router on disk equals the diff.
