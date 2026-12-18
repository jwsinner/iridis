# ide-fs

Workspace walk, git ignore rules (matched by gitoxide's `gix-ignore`), the project tree with stable IDs, OS file watchers
with bounded storm handling, decisions for open documents whose files change on disk, the
session file, and file operations (spec ED-04, UX-02, G8; tickets B-03, B-06).
UI-independent (tickets §4); hot-crate rules apply (§3.4, ADR 0145).

Decisions: [0140](../../docs/adr/0140-ide-fs-walker-and-ignore-engine.md) walker and ignore
engine, [0141](../../docs/adr/0141-ide-fs-tree-model.md) tree model,
[0142](../../docs/adr/0142-ide-fs-watcher-backend.md) watcher backend,
[0143](../../docs/adr/0143-ide-fs-debounce-storms-and-document-decisions.md) debounce,
storms and document decisions, [0144](../../docs/adr/0144-ide-fs-session-file.md) session
file, [0145](../../docs/adr/0145-ide-fs-hot-crate-and-fs-walk-budget.md) hot crate and
`fs.walk` budget, [0146](../../docs/adr/0146-ide-fs-file-operations.md) file operations,
[0147](../../docs/adr/0147-ide-index-keeps-its-walker.md) ide-index's walker.
Performance: [docs/perf/b-03-walk.md](../../docs/perf/b-03-walk.md) — `fs.walk` at
**≈ 1.5–1.6× floor** on the 10k and 100k fixtures; a 10k-file storm settles into one tree
update in ≈ 200 ms with bounded memory.

## Model

| Item | What |
|---|---|
| `walk(root, &WalkOptions)` → `ProjectTree` | Pre-order `Vec<Entry>` (dirs first, ASCII-case-insensitive), names in one arena, `parent`/`subtree_end` indices, `EntryId` per path, `EntryFlags` |
| `EntryFlags` | `IGNORED` (git rules), `DEPENDENCY` (root `deps/`), `BUILD` (root `_build/`), `UNLOADED` (not walked yet), `SYMLINK` |
| `tree.file_count()/file_rel_path(n)/file_entry(n)` | Ordinary files only (not ignored, deps or build): quick-open and search input |
| `tree.refresh(&[DirtyDir])`, `load_subtree(id)`, `unload_subtree(id)` | Next immutable tree; unchanged subtrees copied, IDs kept |
| `tree.find(path)`, `find_rel`, `index_of(id)`, `children(ix)`, `path(ix)`, `rel_path(ix)` | Lookups (case-insensitive and `\\?\`-tolerant on Windows/macOS) |
| `watch::FsWatcher` | notify 9 + debounce thread → `FsBatch { changes, rescan }` |
| `docs::decide`, `decide_batch`, `resolve` | What to do with open `ide_doc` documents (table in ADR 0143) |
| `session::SessionStore` | `load(root)`, `load_last()`, `save(&Session)` (atomic) |
| `ops::{create_file, create_dir, rename, move_to, request_delete}` | No clobbering; deleting needs `DeleteRequest::confirm()` |
| `service::FsWorkspace` | All of the above on one background thread, publishing `Arc<ProjectTree>` snapshots |
| `read_text`, `write_text_checked`, `FileStamp` | The demo's conflict-checked text I/O (ADR 0034); kept until the GUI saves through ide-doc |

What is walked by default (`WalkOptions::default()`): everything except `.git`/`.hg`/
`.svn`/`.jj`; `.gitignore`, `.ignore`, `.git/info/exclude` and `core.excludesFile` are
honored as git does (tested against `git check-ignore`; one known difference on patterns
like `a**/b`, ADR 0140). `deps/`, `_build/`,
ignored directories, symlinked directories, `node_modules`, `.elixir_ls` and `.expert` are
**listed** but not walked (`UNLOADED`) until `load_subtree`; ignored files are listed with
`IGNORED`.

## GUI integration (what `ide-ui` must change; nothing in ide-ui was changed by B-03/B-06)

The current GUI keeps compiling and working unchanged (`tests/gui_contract.rs` exercises
every call it makes). Visible differences with the unchanged GUI: `deps/`, `_build/`,
`cover/`, `doc/` now appear as folders that look empty when expanded, and git-ignored
files appear undimmed. **Interim one-liner** in `workspace.rs` to keep the demo's look
until the steps below land:

```rust
let opts = WalkOptions {
    skip_dirs: ide_fs::DEFAULT_SKIP_DIRS.iter().chain(&["deps", "_build"])
        .map(|s| s.to_string()).collect(),
    show_ignored: false,
    ..WalkOptions::default()
};
```

The B-03/B-06 UI work, in order:

1. **Open a folder through `FsWorkspace`** (replaces the `ide_fs::walk` task in
   `workspace.rs::open_folder`):

   ```rust
   let (tx, rx) = smol::channel::unbounded::<()>();          // or any async channel
   let ws = FsWorkspace::open(&root, WalkOptions::default(), WatchConfig::default(),
                              move || { let _ = tx.try_send(()); });
   cx.spawn(async move |this, cx| while rx.recv().await.is_ok() {
       this.update(cx, |this, cx| while let Some(ev) = this.fs.try_recv() {
           match ev {
               WorkspaceEvent::Tree(t) => this.set_tree(t, cx),          // Arc<ProjectTree>
               WorkspaceEvent::Changes(b) => this.on_disk_changes(b, cx), // step 4
               WorkspaceEvent::Warning(w) => this.status.notice(w),       // e.g. watch limit
           }
       }).ok();
   }).detach();
   ```

   The first `Tree` arrives after the walk (≈ 7 ms for 10k entries); later ones only when
   something changed, at most one per debounced batch. Call `ws.keep_watching(paths)`
   with open documents' paths when tabs change (documents inside `deps/` etc.).

2. **File tree keyed by `EntryId`** (`file_tree.rs`): keep expansion as a set of
   `EntryId`s, not a `Vec<bool>` by index, so it survives updates; map the selection
   through `tree.index_of(id)`. Build `SharedString` names per *visible* row (or cache by
   `EntryId`), not for every entry on each snapshot. Rendering per row:
   - `flags.intersects(IGNORED | DEPENDENCY | BUILD)` → muted foreground (theme
     `muted_foreground`); `DEPENDENCY`/`BUILD` folders may carry a small badge
     ("deps", "build").
   - `flags.contains(SYMLINK)` → link overlay icon.
   - A directory with `UNLOADED` shows a chevron; expanding it calls
     `ws.load_subtree(id)` and shows a spinner row until the next `Tree`; collapsing a
     loaded `deps/` may call `unload_subtree` to free memory.
   - Rows remain `uniform_list` over the visible-row vector (unchanged), so scrolling
     stays at display refresh rate.

3. **Create / rename / delete / reveal** (context menu and keys):
   `ops::create_file(dir, name)`, `ops::create_dir`, `ops::rename(path, new_name)`; show
   `io::Error`'s message inline (validation errors are sentences). Delete:
   `let req = ops::request_delete(&path)?;` → modal "Delete `lib/` (42 files, 3
   folders)? This cannot be undone." (`req.more` → "more than …") → `req.confirm()`.
   After each operation `ws.refresh(parent_dir)` for an immediate update; open tabs of a
   renamed/deleted file follow the `Changes` event. Reveal = the existing
   `FileTree::reveal(path)` plus "Reveal in Files/Finder/Explorer" (`open`/`xdg-open`/
   `explorer /select,`), a UI concern.

4. **External changes of open documents** (`on_disk_changes`):
   - With ide-doc documents (after B-02): `docs::decide_batch(&store, &batch, |id|
     saving.contains(&id))`, then per action:
     `Reload` → `LoadedFile::read`, `EditorState::set_value`, `doc.reload_from_view`;
     `AdoptStamp(s)` → `doc.set_disk_stamp(Some(s))`; `Conflict(s)` → a banner on the
     editor: "*name* changed on disk. **Compare** · **Reload** · **Keep mine**" (Compare
     opens a diff of `docs::read_disk_text(path)` against the buffer and ends in one of
     the other two; Keep mine → `doc.set_disk_stamp(Some(s))`); `Moved { to }` →
     `doc.set_path(Some(to))` and retitle the tab; `Deleted { dirty }` → tab title struck
     through / "(deleted)", text kept, saving asks "Recreate the file?" and forces the save;
     `Deferred` → run `decide` again after `finish_save`.
   - Until then (the demo's `FileStamp` tabs in `editor.rs`): for each open tab whose path
     `batch.touches(path)`, compare `ide_fs::current_stamp(path)` with the tab's stamp and
     apply the same table (clean → reload silently, dirty → banner). This is what G8 tests.

5. **Session restore** (`paths.rs`, `main.rs`): `SessionStore::new(data_dir().join(
   "sessions"))`; before the first window is shown call `load_last()` (≈ 20 µs) to get the
   root, documents in tab order, active index and the UI's own `view`/`layout` strings;
   open the active document first (visible + highlighted), the others after. Save
   (debounced ≈ 1 s after a tab, cursor or layout change, and on quit) with
   `SessionStore::save`. Store per-document cursor/selection/scroll in `view` (any format
   the UI likes, e.g. JSON) and the stamp from `doc.disk_stamp().map(Into::into)`. This
   replaces `last-folder.txt`.

## Tests and benchmarks

```text
cargo test -p ide-fs                                   # unit + parity + watcher + contract
cargo test -p ide-fs --test ignore_parity              # vs git check-ignore (skips without git)
cargo test -p ide-fs --test watch -- --nocapture       # storm numbers
cargo run --release -p ide-fs --example walk_ratio     # achieved ÷ floor table, any OS
cargo bench -p ide-fs --bench wall_fs                  # criterion
cargo xtask bench instr --package ide-fs               # instruction counts
```

Windows-only tests (`\\?\` long paths, case-insensitive `find`, reserved names) are under
`cfg(windows)`; they compile in the cross check (`cargo xwin check -p ide-fs --tests
--target x86_64-pc-windows-msvc`) and run on the Windows CI tier.
