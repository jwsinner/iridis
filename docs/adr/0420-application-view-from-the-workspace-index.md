# 0420 — Application view from the workspace index: one immutable model built off the UI thread, swapped in by pointer; `ttw.s2` marked when it is shown; the prefetch outline removed

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-03, under spec §13.0 · **Tickets:** C-03 (also P-06's deferred "application view from the index")

## Context
Before C-03 the Application view was an outline: the prefetch thread parsed every project
file with tree-sitter after the walk (`prefetch::outline_tree`), the workspace kept a
`Vec` of per-file outlines, patched it on edits and disk changes, and built the symbol
picker's items from it when the index was not there yet. `ttw.s2`
(`index.syntactic_ready`) was "outline built and applied, plus the test tree" (ADRs 0110,
0270, 0351). On phoenix-with-deps (1,110 project files) that outline took ~900 ms after
launch (docs/perf/p-06-caches.md), while the workspace index (P-06, ADR 0351: project and
`deps/`, cached) is published ~100 ms after launch. The index covers what stage 2 asks
for ("across workspace and deps": outline, symbol search, test tree, jump to module);
ADR 0110 said the marker would move when the index arrived.

C-03 asks for app → module → function/arity → clause from the index, the provisional
application model first and the probed one next, umbrella apps, virtualized rows,
filtering and keyboard navigation, incremental update by pointer swap, and no per-frame
allocation.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Keep the prefetch outline for the tree, add apps from the application model | ~900 ms of parsing on phoenix per cold open on the prefetch thread, competing with the index build; two sources for one fact | Two code paths that must agree with Ctrl+T and go-to-module | Unchanged |
| B. Build rows directly from the index table in the view on every render or change | Row building on the UI thread (37 k table rows on phoenix, most of them `deps/`) | Simple | Same |
| **C. One immutable `BrowserModel` built on the background executor from the index, the application model, parsed files and Expert's facts; the view swaps an `Arc`** | UI thread: one pointer swap per change, the old model freed off-thread; rows are indices into the model | One model, testable without a window | Selection and expansion survive swaps |

## Decision
Option C.
- **Model** (`crate::app_browser::model`): `build(&Inputs) -> BrowserModel`, pure. Modules
  and functions of project files (not `deps/`) come from the index table; a file parsed for
  its clauses (ADR 0421) or open in an editor supplies its own entries in source order;
  Expert's definitions the index lacks are added and labelled (ADR 0423). Slots are the
  application model's apps (an umbrella's `apps/*`), then "Other files"; each has
  Modules and Tests groups (test dirs from the model, `_test.exs` without one). Labels,
  clause counts, the summary line and one lower-cased "hay" string for the filter
  (ADR 0422) are built here, so rendering formats no text.
- **Inputs** change on: a new index (`index_published`), a new application model
  (provisional from `files::detect`, then probed, ADR 0192), a parsed file, an
  open buffer's parse, Expert's facts. Every change calls `app_rebuild`: one build at a
  time on the background executor, requests during it coalesce into exactly one more.
  The result is applied by `OutlineView::set_model` (one `Arc` swap; expansion and
  selection kept by name) and the previous model is dropped on the background executor.
- **View** (`crate::outline::OutlineView`): `uniform_list` over a `Vec<Row>` of small
  `Copy` indices (`Slot`, `Group`, `Module`, `Function`, `Clause`) that is refilled (not
  reallocated) when the model, the expansion or the filter changes. Row elements are only
  built for the visible range; their text is the model's `SharedString`s (no `format!`
  per frame). A module row shows its file name only when it is not the one the name
  implies (`SampleBank.AccountSupervisor` in `account_supervisor.ex` shows none;
  `SampleBank.Formattable.Atom` in `formattable.ex` does); names keep their width and the
  file name or clause count is cut first.
- **Phase `app.browser_ready`** (`ide-perf` `Phase::AppBrowserReady`, discriminant 37,
  appended after 35–36 from main) is marked when the folder's first model is applied.
- **`ttw.s2`** (`index.syntactic_ready`) is now marked when the Application view shows
  the workspace index and the test tree is discovered. Ctrl+T and go-to-module already
  read that index (ADR 0352), so stage 2 now really covers `deps/`. On the library the
  marker moves later (it used to land before the first frame); on phoenix-with-deps it
  moves earlier (docs/perf/c-03-app-browser.md). Numbers before and after are not
  comparable; the perf doc says so.
- **Removed:** the prefetch outline (`prefetch::outline_tree` and its channel), the
  workspace's outline `Vec` and its patching on edit and disk change, and the symbol
  picker's outline fallback before the index (Go to Symbol lists nothing in the few tens
  of milliseconds between `ttw.s1` and the first index). The `ttw.s3` probe takes project module names from the index.
- **About** shows "Application view: N modules · M functions (K from Expert) · index #G ·
  built in X ms · F files parsed".

## Consequences
- The prefetch thread no longer parses the project; the index worker does it once, with
  its caches (warm opens read nothing unchanged, ADR 0303).
- The view needs the index: until it is published (a few tens of ms after `ttw.s1` on the
  library) the Application view shows its spinner.
- A model is rebuilt in full for any change; on phoenix-with-deps a build takes a few
  milliseconds on a background thread (perf doc), so incremental model patching is not
  needed.
- Restricted mode is unchanged: the index and the provisional model run nothing.
