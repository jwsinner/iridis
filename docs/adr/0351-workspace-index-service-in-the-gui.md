# 0351 — The workspace index in the GUI: one worker per folder, started after `ttw.s1`, built from the caches, published by one pointer swap, phase `index.workspace_ready`

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-06, under spec §13.0 · **Tickets:** P-06

## Context
P-01 and P-03 built the dependency cache (`DepCache`, ADRs 0260–0262) and the project
entry (ADR 0303), so `index_workspace_cached` on a warm cache reads no unchanged source
file. The GUI never called it: Ctrl+T listed outline symbols of open files only, and
nothing in the window could find a module outside the open tabs without Expert.

Five questions decide how the index fits in the window:
- **when** the first build starts, given that `ttw.s1` (tree plus restored file drawn) is
  the headline metric and the machine has few cores to spare at startup;
- **how many threads** the build may use;
- **what triggers a rebuild**, and how bursts of triggers are handled;
- **how the UI gets the result** without waiting or copying 37 k rows on the UI thread;
- **what is measured**, so the perf harness can see the index.

Measured on `phoenix-with-deps` (2,868 files, 37,289 symbols, 156 locked dependencies;
details in `docs/perf/p-06-caches.md`): a warm build (every dependency and project file a
cache hit) takes 13–50 ms on 4 threads depending on machine load; a cold build (nothing
cached) 50–130 ms. Building the picker rows from the table takes 16–27 ms.

## Decision
- **One worker thread per open folder** (`windex::Worker`, thread `iridis-index`). It owns
  the build loop; the UI sends `Build(reasons)` and receives `Arc<Published>` results on an
  `async_channel`, which a GPUI task awaits. Dropping the worker (folder closed or
  replaced) sends `Stop`; the thread exits after the build in progress without being
  joined.
- **Start after `ttw.s1`.** `Workspace::maybe_ttw_s1` starts the first build right after it
  marks `editor.file_visible`. When `ttw.s1` does not happen within 1.5 s of the first
  tree (the restored file failed to load, no file to restore, a non-Elixir folder), a
  fallback timer starts it. The index is never on the `ttw.s1` path.
- **At most 4 scanner threads**, half the logical CPUs (`(n / 2).clamp(1, 4)`), so the UI
  thread and the tree-sitter outline of `ttw.s2` keep cores.
- **One app-wide `DepCache`** (`windex::cache()`), project entry on. It lives in the user
  cache directory, or `<IRIDIS_DATA_DIR>/cache/index` when that override is set (the same
  rule as the tree cache, ADR 0350), so perf runs keep their cold and warm states apart.
- **Rebuild triggers:** `mix.lock` changes in the folder root; a finished `mix deps.*` job
  for the folder (`deps.get`, `deps.update`, `deps.unlock`, …, not `deps.compile`),
  delivered by one app thread subscribed to the ide-mix job queue; changed `.ex`/`.exs`
  files outside `_build/` and `.git/`; a watcher rescan. With the caches warm a rebuild
  reads only what changed. Non-open requests wait 40 ms, and every request that arrives
  before the build starts is merged into it; requests during a build produce exactly one
  more build.
- **Rows on the worker.** The worker takes the table out of the `CachedIndex`, then builds
  the Ctrl+T rows (`Arc<[PickerItem]>`, shared relative paths per file) and their
  candidates, and the per-file module ranges used by go to definition. Only after sending
  the result does it wait for the cache writes.
- **One pointer swap.** The UI replaces `Rc<RefCell<Option<Arc<Published>>>>` (the handle
  the editors and the picker share). The previous `Published` is dropped on the
  background executor, so freeing 37 k rows never lands on a frame.
- **Phase `index.workspace_ready`** (ide-perf `Phase::WorkspaceIndexReady`, discriminant
  32, appended after Phase E's runtime phases 25–31) is marked the first time a folder's index is published. `ttw.s2`
  (`index.syntactic_ready`) keeps its meaning: outline of the project plus test discovery.
- **Quit** waits up to 150 ms for a build in progress and its cache writes (inside GPUI's
  200 ms quit window), so the next start finds the cache.
- **Perf hook** `IRIDIS_PERF_INDEX_LOOP=1`: request a new build every time one is
  published. With `IRIDIS_PERF_EDIT` it measures `edit.input` while the index builds
  without pause.
- The About dialog shows the last build's report: files, symbols, time, threads, and the
  cache's locked, stat and project hits and misses.

## Alternatives considered
- **A. Build the index on the walk's first tree, in parallel with opening the restored
  file.** Earlier symbols, but it competes with the tree-sitter parse and the first frames
  for the same cores. On this machine `ttw.s1` is 40–100 ms of mostly CPU work, so 4
  scanner threads on top would show up in the headline metric. Rejected.
- **B. Build on the GPUI background executor.** No thread of our own, but the executor's
  threads also run the tree-sitter outline, the file picker's rows and git status; a
  70–130 ms cold build would hold several of them. A dedicated thread with its own scanner
  pool is predictable. Rejected.
- **C. Rebuild only on `mix.lock` and `deps.*` jobs, keep project files from the first
  build.** Cheaper, but Ctrl+T would miss every module created since the folder opened.
  With the project entry a files rebuild costs one stat per file plus the changed files.
  Rejected.
- **D. Publish the `SymbolTable` and build picker rows lazily on the UI thread when Ctrl+T
  opens.** 16–27 ms on the UI thread on the first Ctrl+T of every build. Rejected.
- **E. Reuse `ttw.s2` for the index.** It would change a budgeted metric's meaning and
  hide the outline's cost behind the index's. Rejected: a new phase, appended.

## Consequences
- Ctrl+T searches every module, function, macro, struct, type and callback of the project
  and its dependencies once the index is published; project rows come first.
- Go to definition has a syntactic fallback when Expert is not ready or finds nothing
  (ADR 0352).
- `Phase` gains discriminant 32. It was 25 on the branch and was renumbered when
  merging main, where Phase E had taken 25–31. Trace files name phases, so nothing reads
  the number.
- The Application view (C-03) still draws from the tree-sitter outline of `ttw.s2`
  (~0.9–2 s on phoenix-with-deps). It could draw from this index once it covers the
  outline's fields. Deferred.
- The tree cache is saved when the folder closes or the app quits, not periodically. A
  crash loses the last session's tree, and the next open walks. Deferred.
</content>
</invoke>
