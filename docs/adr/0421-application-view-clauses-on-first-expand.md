# 0421 — Application view clauses: parsed per file on a module's first expand, open buffers from the editor's parse, re-stat on every rebuild

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-03, under spec §13.0 · **Tickets:** C-03

## Context
NV-01 asks for app → module → function/arity → clause, and §3.2 shows a clause count on
each function (`create_user/1 (2 clauses)`). ADR 0420 builds the view from the workspace
index. Its table (`ide_index::SymbolTable`) has one 24-byte `Candidate` row per module and
per function name and arity range, with the line of its first clause. It has no clauses.
The extractors produce them (`FileSymbols::clauses`), but `add_rows` drops them, and the
dependency and project caches store rows only (`depcache/format.rs`: 24 bytes per row,
the last one a pad byte).

The clause rows show the clause head as written (`def deposit(%{} = acc, amount) when
amount > 0`), so a clause needs its line and the text of that line.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. Clauses in the index: a clause side table (line, arity, guard) and a clause count in the pad byte of every cached row; heads read lazily | Every build carries ~1 clause row per function, project and `deps/` (37 k rows on phoenix-with-deps, most of them dependencies the view never shows); cache format bump, every cache rebuilt once | Touches the hot crate's table, the cold merge, both cache formats, the golden dumps and instruction benches | Counts up front | Heads still need the source |
| B. Re-scan every project file when the model is built | ~15–40 ms of reading and scanning per build on phoenix-with-deps (1,110 files), on every rebuild, and it undoes the project cache's "read nothing unchanged" (ADR 0303) | Small | Counts and heads up front | |
| **C. Parse a file when one of its modules is first expanded; open buffers from the editor's own parse** | Nothing at startup or per rebuild; one file read and parsed (tree-sitter, 0.1–5 ms) off the UI thread per first expand | ui-only; reuses `outline::adapter` (the editor's breadcrumb and outline mapping) | Function rows appear at once, clause counts and chevrons one model swap later (one or two frames) | Unsaved edits show in the view, as before |

## Decision
Option C.
- A module whose file has no detail expands at once with its functions from the index
  and emits `OutlineEvent::NeedDetail(path)`. The workspace reads and parses the file on
  the background executor (`outline::adapter::IndexSource`: tree-sitter, the same mapping
  as the editor's), stores it as a `Detail` (`DetailSource::Disk(len, mtime)`) and
  rebuilds the model. From then on that file's modules, functions and clauses come from
  the detail, in source order, with heads and counts.
- An open buffer's parse (`EditorsEvent::Outline`, after typing pauses or the parse lands)
  is a `DetailSource::Buffer` detail and replaces the disk one, so unsaved edits show.
  Buffer details are dropped on the next rebuild after the tab closes.
- Every rebuild re-stats the disk details (a few files: the expanded ones) and re-parses
  those whose length or modification time changed, on the background executor, so a file
  changed outside the editor shows its new clauses with the index rebuild that follows the
  watcher event.
- Duplicate requests while a parse runs are ignored; a detail that arrives after the
  folder changed is dropped.

## Consequences
- The index, its caches and its benches are unchanged.
- A function's clause count appears once its module was expanded (functions are only
  visible then), one model swap after the expand.
- Filtering matches module and function names, not clause heads (they are not known for
  unexpanded files).
- Option A remains open if clause counts are needed elsewhere (a "functions with N
  clauses" search, the inspector): the pad byte in the cached row is free.
