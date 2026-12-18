# 0193 — GUI on `FsWorkspace`: startup walk handed over, tree keyed by `EntryId`, disk checks off the UI thread, file operations

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-01 GUI lane, under spec §13.0 (lead agent reviews) · **Tickets:** B-03, B-06 (GUI part)

## Context
`crates/ide-fs/README.md` §GUI integration lists the GUI's side of B-03/B-06: open folders
through `FsWorkspace`, key the tree by `EntryId`, dim ignored, `deps/` and `_build/`
entries, load lazy folders on demand, handle external changes of open documents, and add
file operations. It also asked the GUI to drop its interim `tree_walk_options()`. The
choices it left open all touch `ttw.s1` and `ttw.s2` (the startup walk and outline run in
`main()` before the UI, ADR 0110) and the no-UI-thread-I/O rule. Priorities:
performance, developer experience, UI polish.

## Research
- `FsWorkspace::open` walks on its own thread and publishes the first `Tree` about one walk
  later (0.6 ms for `fixtures/library`, ~7 ms for 10k entries per `docs/perf/b-03-walk.md`).
  Its `wake` callback runs on that thread. `FsWorkspace` is `Send`, and dropping it joins
  the thread.
- `EntryId`s are interned per workspace. A second, independent `ide_fs::walk` would give a
  tree whose IDs aren't guaranteed to match, so expansion would reset when the workspace's
  first tree replaced it.
- `ide_fs::docs::decide_batch` needs `&DocStore`, which lives on the UI thread. It `stat`s,
  and it reads and hashes a file whose length or mtime changed. `ide_doc::disk_state(path,
  &stamp)` is the same check without the document, so it can run anywhere.
- gpui has no cross-thread waker of its own. `async-channel` 2.5 is already in the lock
  file (through gpui; MIT OR Apache-2.0), so using it adds no new crate.
- Building quick-open's list (one `PickerItem` per file) took ~1 ms per 1k files on the UI
  thread in `set_tree`.

## Alternatives

| Startup walk | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Prefetch thread opens the `FsWorkspace`, waits for its first tree, passes it on for the first frame and outlines it, then hands the workspace to the UI** | One walk, still overlapping UI init: `ttw.s1`/`s2` unchanged | One tree lineage: `EntryId`s stable from the first frame | — | The first wake comes before the UI listens (the bounded channel keeps it; harmless) |
| Keep `ide_fs::walk` in prefetch and open `FsWorkspace` later | Two walks | Expansion can reset at the swap | Flicker possible | — |
| Open `FsWorkspace` in the workspace only | Walk and outline after UI init: `ttw.s2` later | Simplest | — | — |

| Disk changes of open documents | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Collect (doc, path, stamp, rename) on the UI thread; `disk_state` and the new content read on the background executor; apply ADR 0143's table back on the UI thread** | No `stat`/read/hash on the UI thread | Mirrors `decide_batch` (~40 lines) | Clean buffers reload silently | Duplicates ide-fs's decision table (kept in sync by reference to ADR 0143) |
| `docs::decide_batch` on the UI thread | A read + hash per changed open file in a frame | No duplication | Same | Breaks the no-UI-I/O rule for big files |

## Decision
- **Startup and folders** (`fsws.rs`, `prefetch.rs`, `workspace.rs`): as in the bold row.
  A folder opened later opens its own `FsWorkspace`, and its first `Tree` goes through the
  same `walked` path. `WalkOptions::default()`: everything is listed, with `deps/`,
  `_build/` and ignored folders lazy and flagged. `tree_walk_options()` is gone. The old
  folder's workspace is dropped on the background executor. Each wake drains every queued
  event. Open tabs' paths go to `keep_watching` when tabs change. Quick-open's list is
  rebuilt on the background executor for each snapshot.
- **Files navigator** (`file_tree.rs`): expansion, selection, pending loads and cached
  names are keyed by `EntryId`. Names are built when a row first shows. Ignored entries and
  `deps/`/`_build/` are dimmed, and top-level `deps`/`build` folders carry a badge.
  Symlinks get a link icon. Expanding an `UNLOADED` folder sends `load_subtree` and shows a
  "Loading…" row with a spinner until the snapshot arrives.
- **Changes** (`Workspace::disk_changed`): every changed path goes to
  `ProjectServices::file_changed` (re-probe triggers, ADR 0192). Open documents follow the
  bold row: Touched → adopt stamp; Modified and clean → reload (content read off-thread)
  with a notice; Modified and dirty → a banner over the editor, "*name* changed on disk"
  with **Reload** / **Keep mine**, and a warning mark on the tab; renamed → the tab follows;
  deleted → the tab title is struck through and saving asks to recreate the file (the
  existing save-conflict prompt). A change during our own save is checked again when the
  save ends (ide-fs's `Deferred`). Elixir files that aren't open are re-outlined off-thread,
  so the Application view follows external edits.
- **File operations** (`workspace_files.rs`): **New File…** (a name with `/` creates the
  folders), **New Folder…**, **Rename…** (F2 in Files) and **Delete…** (Del in Files),
  through `ide_fs::ops`, off the UI thread. They apply to the navigator's selection, else
  the active file. Validation errors show inline in the dialog. Delete asks "Delete `lib/`
  (12 files, 2 folders)? This cannot be undone." from `DeleteRequest` ("more than" at the
  limit), with Cancel focused. Each operation refreshes the parent folder at once.

## Reasoning
Performance: there is still one walk, overlapping UI init. Snapshots cost the UI thread a
row rebuild (O(visible)), and the per-file list and every disk check run off-thread.
Developer experience: there is one tree lineage and one event entry point, the GUI uses
ide-fs as documented, and the only duplicated logic is a small, documented table. UI
polish: the tree keeps its state while files change around it, external edits never
silently replace unsaved work, and destructive operations say exactly what they remove.

## Consequences
- Left for later: **Compare** in the conflict banner (a diff view), "Reveal in
  Explorer/Finder", a context menu (operations are in the palette and on keys), unloading
  collapsed `deps/`, and step 5 (session restore through `ide_fs::session::SessionStore`;
  the existing `session.txt` restore keeps working).
- G8 (external change while dirty never loses text) holds by construction: a dirty buffer
  is never replaced without the user's Reload.

## How to overrule
Separate walks: let prefetch call `ide_fs::walk` again and open `fsws::open` from the
workspace. Disk checks on the UI thread: replace `Editors::check_disk` with
`ide_fs::docs::decide_batch`.
