# 0904 — Facts and rows are built off the UI thread; rebuilt after the index publishes and on relevant disk changes

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0890, 0902

## Context
The facts take milliseconds to build and the view's rows need the workspace index (where
an action is defined), so neither can be built on the UI thread. They must stay current
as files change, without rebuilding on every keystroke.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Rebuild on every edit (unsaved text) | a build per pause | live routes while typing | — | buffers vs disk drift |
| B. Rebuild from disk after the index's first publish and on a disk change to `.ex`, `.exs`, `.heex`, `mix.lock` or config, debounced 150 ms; rows on the background executor; one pointer swap | a build per save burst, reusing unchanged files | current after save | rows replace in one frame | edits show after save |

## Decision
B.

- `phoenix_index_published` does the first build. After that, `phoenix_disk_changed`
  filters paths and debounces 150 ms. A build in flight sets `again`, so a burst gives
  at most one more build.
- `FrameworkFacts::build(root, prev)` runs on the background executor and logs one
  `framework:` line (files, read, parsed, reused, µs). The result replaces the shared
  `Facts` handle, which the editors read for definition, completion and checks. The open
  HEEx tabs are then checked again.
- `phoenix_models` builds the route, schema and migration rows in the background from the
  facts, the index's `SymbolTable` and the last Mix output. The view only filters and draws.
- The handle and the state are reset when a folder opens.

## Consequences
- A save that touches no relevant file costs nothing.
- In the app on the experiment project: 39–40 files, 16–17 parsed, 11–20 ms per cold
  build in debug. A release rebuild with nothing changed is about 0.25 ms.
