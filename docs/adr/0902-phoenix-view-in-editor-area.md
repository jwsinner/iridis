# 0902 — Placement: one Phoenix view in the editor area with Routes, Schemas and Migrations tabs

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0903, 0905

## Context
Three browsers: routes, schemas and migrations. Each is a table that wants width, with
a detail area. The bottom docks (RUN, Problems, REFERENCES) are narrow, and the sidebar is
the file tree and outline.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Three sidebar panels | — | cramped columns | IntelliJ's endpoints tool window is wide | — |
| B. One aux view in the editor area (like Settings or Git log) with three tabs | — | full width; one place for Phoenix and Ecto | IntelliJ/Xcode-style tabbed inspector | one more aux kind |
| C. Bottom dock tabs | — | short, with the RUN output competing | — | — |

## Decision
B. `Aux::Phoenix { view }`, owned by the workspace (`PhoenixUi`).

- **Routes:** a table with verb, path, handler, pipelines and uses columns, and a kind
  icon (LiveView, forward, socket, library macro). A detail strip shows "Defined in"
  (the action), "Route at" (the router line) and Find Uses. Above the table is the Mix
  line: "Read from the source. Check with Mix to confirm." with "Check with mix
  phx.routes", then its result.
- **Schemas:** a list and a detail pane with fields (implied ones marked), associations,
  embeds, changesets and migrations, each a link.
- **Migrations:** ADR 0901.
- Clicking a row selects it. Enter, or the row's links, go to the action, schema or file.
  The filter (Ctrl/Cmd+F) is a lower-case substring test over a prepared haystack per row.
- Empty states say why: no Phoenix in `mix.lock`, no router, no Ecto, no schemas, no
  migrations, or "Reading the routers, schemas and migrations…".
- Untrusted: the routes and schemas work in full. A banner says "Restricted Mode: read
  from the source only." with Trust Folder….

## Consequences
- The tables are uniform lists (only visible rows are laid out), so a large router does not
  cost a frame.
