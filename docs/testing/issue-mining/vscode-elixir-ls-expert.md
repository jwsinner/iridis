# Iridis issue-mining, phase 1: bug classes from other IDEs' trackers

Repo state: `main` at 57e9064, read only. Sources: microsoft/vscode, elixir-lsp/elixir-ls,
elixir-lsp/vscode-elixir-ls, expert-lsp/expert (Iridis pins Expert 0.2.6, released 2026-12-08).

Issue summaries below are my own words. Code quoted is Iridis code only.

## How to read this

- **Severity:** data loss (5) > crash (4) > hang (3) > wrong result (2) > annoyance (1).
- **Likelihood:** how likely the bug is to hit at least one of 5–10 alpha testers in the alpha period. Low (1), Medium (2), High (3); "Low–Medium" counts 1.5.
- Entries are ordered by severity × likelihood. Covered and Immune classes keep only a residual, regression-level likelihood, so they sit at the bottom.
- **Verdicts:**
  - **Exposed:** the preconditions are visible in the code (a probe is noted where one confirmed it).
  - **Likely:** the code points that way, but it was not confirmed.
  - **Covered:** a named test exists.
  - **Immune:** the design rules the bug out.
  - **Unknown:** not enough evidence either way.

### Probes run (scratch copy of `ide-doc`, nothing in the repo touched)

The probe crate is `probe/p` (`main.rs`, `bin/seq.rs`, `bin/race.rs`), linked against a copy of `crates/ide-doc`.

| # | Probe | Result |
|---|---|---|
| P1 | Open a file through a symlink, edit, `SaveJob::run`. | The save returned Ok, but `link.exs` is now a regular file. `real.exs` still has the old text. |
| P2 | Save a 2-line edit of an 88,000-byte file with `RLIMIT_FSIZE`=32 KiB, standing in for disk full or quota. | Save error "File too large". The file on disk is now **32,768 bytes of the new text: the original is destroyed**. |
| P3 | Job A (Ctrl+S) is captured, the user types, job B is captured, A runs, then B runs. | B fails with "the file changed on disk", a false conflict. |
| P4 | A runs on a thread while B runs on the caller's thread, as a background save racing `save_all_blocking` or `save_all_now`. 200 rounds, 3.4 MB file. | In **22 of 200 rounds, B reported success but the disk held A's older text**. 0 rounds left garbage, 0 rounds raised a conflict. |

---

## Ranked catalogue

### 1. EXP-01: Expert 0.2.6 runs `mix deps.get` against the user's own `deps/` and `mix.lock` on every engine start

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/1066 (Expert "upgrades project packages", touches `mix.lock`)
  - fix https://github.com/expert-lsp/expert/pull/1067, merged 2026-12-16, after 0.2.6
  - related https://github.com/expert-lsp/expert/issues/534 (endless "fetch deps?" loop in a monorepo)
- **Symptom:** opening a project changes `mix.lock` and `deps/` without the user asking. New deps are locked and fetched, and requirement changes are resolved. Git shows lock diffs nobody made.
- **Root cause:** in 0.2.6, `Engine.Build.Project.do_compile/4` calls `prepare_for_project_build` on the initial compile (`initial?`) whenever hex.pm is reachable. That runs `mix local.hex --force --if-missing`, `local.rebar` and `deps.get`. The project config only overrides `build_path`, so `deps_path` and `lockfile` are the user's own. I read the 0.2.6 sources via the contents API (`apps/engine/lib/engine/build/project.ex`, `state.ex`). PR 1067 moves both into `.expert/` and copies the lock instead.
- **Iridis area:**
  - `crates/ide-lsp/src/launch.rs`: spawns `expert --stdio` in the root, user env, no `HEX_OFFLINE`.
  - `crates/ide-ui/src/services.rs:226`: settings are only `workspaceSymbols`.
  - ADRs 0082 and 0311 assume Expert's `deps.get` is harmless ("the second finds nothing to do").
  - `ide-hex::fetch` `DepTransaction`: the rollback restores only files "exactly as this operation left them".
- **Verdict: Exposed.**
  - The pinned server does it on every engine start, including crash restarts, when online.
  - No setting in 0.2.6 turns it off, since it is not the `autoFetchDependencies` path.
  - It also races Iridis's own Add Dependency transaction. Expert can write the lock first, after which F-03a's Restore sees a lock "changed elsewhere" and refuses.
- **Proposed test:** gated Elixir test, `crates/ide-lsp/tests/expert.rs`, online host, Linux and macOS.
  - Fixture: a copy of `fixtures/library` with one extra dep in `mix.exs` that `mix.lock` lacks. Use a `git:` dep on a local bare repo under the test tmp dir, so no hex.pm content is needed.
  - Hash `mix.lock` and list `deps/`, start Expert, wait for Ready plus the end of the first build's progress.
  - Expected: `mix.lock` is byte-identical and `deps/` is unchanged. This fails on 0.2.6.
  - Second case: the Add Dependency flow from `ide-hex` tests with Expert running. Expected: Restore still succeeds.
- **Mitigation options for phase 2:** bump to a release containing #1067 when it ships, or run Expert with `HEX_OFFLINE=1`. In 0.2.6 the connectivity check uses its own probe, so test whether that check is honoured. Meanwhile, snapshot `mix.lock` around Expert's first build and warn.
- **Severity:** wrong result, as an unrequested write to tracked files. It is effectively a data-integrity bug.
- **Likelihood:** Medium. Any `mix.exs` that is ahead of its lock (after a pull or branch switch, or while adding a dep) triggers it.

### 2. VSC-01: Overlapping saves of one document: the older text can win, or a false "changed on disk" appears

- **Sources:**
  - https://github.com/microsoft/vscode/issues/142462 (repeated Ctrl+S on a slow write leaves the file stuck dirty; write locks never cleared)
  - https://github.com/microsoft/vscode/issues/116600 (Ctrl+S then Cmd+Q quickly truncated a 37 MB file)
  - https://github.com/microsoft/vscode/issues/292383 (auto-save racing an editor close)
- **Symptom:**
  - (a) Two saves of the same document overlap. The later, newer save reports success, but the file ends up with the earlier text. The watcher then silently reloads the older text into the clean buffer, or the app quits with it on disk.
  - (b) The second save gets "X changed on disk since it was opened" with Overwrite / **Reload from Disk** / Cancel. Choosing Reload drops the edits typed between the two saves. The reload is undoable, but users rarely know that.
- **Root cause:**
  - `Editors::save` (`crates/ide-ui/src/editor/mod.rs:1575`) starts a background `SaveJob` with no per-document guard. `saving` is a `Vec` that is pushed to but never checked before a new save, and `save_ended` removes every entry for the doc when the first save ends.
  - `save_all_now` (before Mix and test runs) and `save_all_blocking` (window close) call `doc.save()` synchronously while a background save may still be in flight.
  - Every job of the process uses the same temp name, `.<name>.iridis-save-<pid>` (`ide-doc/src/io.rs:344`). Two jobs truncate and write the same temp inode. The loser's `rename` fails with ENOENT, and the fallback rewrites the file in place with *its* rope (see VSC-02), even if that rope is older.
  - Each job's `expected` stamp is captured before the other finishes, so a later job sees the first job's write as an external change.
- **Iridis area:**
  - `ide-doc/src/io.rs` (`SaveJob::run`, `write_atomic`, `temp_path`) and `ide-doc/src/document.rs` (`save_job`, `finish_save`).
  - `ide-ui/src/editor/mod.rs` (`save`, `save_ended`, `save_all_now`, `save_all_blocking`); `editor/format.rs:183` (format on save); `editor/vim_keys.rs:458,508` (`:w`, `:wa`).
- **Verdict: Exposed.** P3 is deterministic. P4 lost the newer text in 22 of 200 rounds.
  - Window: one write plus fsync. Rust's `sync_all` is `F_FULLFSYNC` on macOS, which is slow, and it is longer still on network, encrypted or loaded disks.
  - Triggers: `:w` followed quickly by a run-test key, format on save plus a manual save, two quick Ctrl+S with typing between, or Ctrl+S then quit.
- **Proposed tests:**
  - Unit, `ide-doc/tests/files.rs`:
    - Job A, edit, job B; run A then B. Expected: B succeeds, because the store knows A is its own save, and the disk holds B.
    - A on a thread and B on the caller's thread, 200 rounds with jittered start. Expected: the disk always equals the newest version reported saved, and the temp names never collide.
  - Crate integration in ide-ui: two `save` calls on one tab, then `save_all_now` during an in-flight save. Expected: saves are serialized per document (queued, or coalesced to the newest version), with no Conflict prompt and no reload.
  - GUI journey: type, Ctrl+S, type, F-key "run test" within 20 ms. Expected: disk = buffer and the tab is clean.
- **Platforms:** all. macOS is the worst, because of `F_FULLFSYNC`.
- **Severity:** data loss.
- **Likelihood:** Low–Medium.

### 3. VSC-02: The "atomic" save falls back to truncate-in-place on any error: disk full or quota destroys the file

- **Sources:**
  - https://github.com/microsoft/vscode/issues/231542 (save fails with EBUSY, the editor shows the text intact, but the file on disk has been emptied)
  - https://github.com/microsoft/vscode/issues/9589 (no flush to disk, so a crash left a zeroed file)
  - https://github.com/microsoft/vscode/issues/345244 (OOM during recovery truncated a 28 MB file)
- **Symptom:** a save that cannot complete (disk full, quota, EIO, file too large, a vanished network share) leaves the target file truncated or partial. The buffer stays dirty, but anything that reads the file in the meantime sees a broken file: Mix, Expert, git, the user's terminal. A crash or quit before a successful retry loses it.
- **Root cause:**
  - `write_atomic` writes the temp file, then fsyncs and renames. On *any* error it removes the temp and, if the target exists, reopens the target with `truncate(true)` and writes again. The second write fails the same way after the truncate.
  - The same pattern is in:
    - `ide-search/src/project/replace.rs:456` (`fs::write(path)` after a failed temp write; **closed files** in Replace in Files have no buffer behind them)
    - `ide-mix/src/generators/changes.rs:153` (generator output over existing files)
    - `ide-hex/src/planner/plan.rs:286` (`mix.exs` edits)
  - The fallback exists for Windows "rename refused" (sharing violations). It is applied to every error kind.
  - The directory is never fsynced after the rename.
- **Iridis area:** `ide-doc/src/io.rs:358`, `ide-search/src/project/replace.rs:456`, `ide-mix/src/generators/changes.rs:153`, `ide-hex/src/planner/plan.rs:286`. `ide-git/src/write.rs:388` does not fall back, which is good, but it has no fsync.
- **Verdict: Exposed.** P2 turned the original 88,000 bytes into a 32,768-byte prefix of the new text.
- **Proposed tests:** unit tests, one per writer, Linux and macOS.
  - Under `RLIMIT_FSIZE` below the new size, with SIGXFSZ ignored, save over an existing larger file. Expected: Err, and the file is byte-identical to the original.
  - Repeat for `FilePlan::apply_to_disk`, `generators::write_atomic` and `planner::write_atomic`.
  - Windows: only a sharing violation (`ERROR_SHARING_VIOLATION` / `ERROR_ACCESS_DENIED` on rename) may take the in-place path, and that path must write to a full temp copy first. Test with a second handle holding the file open without `FILE_SHARE_DELETE`.
  - Crash case for the `xtask crash` journey: kill -9 during the in-place path. Expected: the original or the new content, never a prefix.
- **Severity:** data loss.
- **Likelihood:** Low–Medium. Developer laptops fill up (Docker, `_build`, PLTs); this host is at 93%.

### 4. VSC-03: The rename-over save replaces symlinks with regular files, and drops hard links, xattrs and ownership

- **Sources:**
  - https://github.com/microsoft/vscode/issues/194856 (saving a symlinked `settings.json` replaced the link with a regular file)
  - https://github.com/microsoft/vscode/issues/49021 (saving reset WSL permission metadata)
  - https://github.com/microsoft/vscode/issues/6363 (saving removed alternate data streams)
- **Symptom:**
  - A file opened through a symlink becomes a plain file at the link's path. The link target never receives the edit, and git shows a type change.
  - Dotfile-managed configs (stow, chezmoi, home-manager) stop being managed.
  - Hard-linked files diverge, and the file's owner, group, ACLs and xattrs reset to the editor's defaults.
- **Root cause:**
  - `fs::rename(tmp, path)` replaces the directory entry at `path`, whatever `path` is. `fs::metadata(path)` follows the link only for the permissions.
  - Open paths are not canonicalized: only the project folder goes through `paths::canonical`.
  - The same applies to Replace in Files, generators, `mix.exs` edits (`ide-hex`), git discard (`ide-git/src/write.rs`) and settings (`ide-ui/src/settings.rs:522`, which also has no fsync and a fixed temp name).
- **Iridis area:** the writers above.
- **Verdict: Exposed.** P1: the save succeeded, `link.exs` is no longer a symlink and `real.exs` is unchanged.
- **Proposed tests:**
  - Unit (ide-doc, ide-search, ide-mix, ide-hex), Linux and macOS:
    - A symlink to a file in another directory: save through the link. Expected: the link is still a symlink and the target holds the new text.
    - A hard-linked file: expected, both names show the new text, or the save warns.
    - A file with mode 0640 and a different group, where the user owns it: expected, mode and group are kept.
  - Settings: a symlinked `settings.txt`, change a setting. Expected: the link survives.
  - Windows: a junction or symlink, later.
- **Severity:** data loss. The edits never reach the intended file, and the user believes they did.
- **Likelihood:** Low–Medium. The Neovim alpha tester is likely to use a dotfile manager, and monorepos symlink shared config.

### 5. VSC-04: Huge files open whole, with no size guard (`erl_crash.dump`, logs, DB dumps)

- **Sources:**
  - https://github.com/microsoft/vscode/issues/51625 (crash after opening several 600 MB files)
  - https://github.com/microsoft/vscode/issues/13187 (crash opening a 35 MB, 13.7M-line file)
  - https://github.com/microsoft/vscode/issues/201463 (repeated crashes on a huge text file)
- **Symptom:** opening a very large file freezes the UI or gets the process OOM-killed. This takes unsaved work in other tabs with it, except what the recovery snapshots hold.
- **Root cause:**
  - `editor::load` runs `LoadedFile::read`: one `fs::read`, a whole-buffer UTF-8 validation, then `SharedString::from(file.text().to_owned())`, a second full copy. The rope and gpui-kit's layout come on top.
  - Nothing checks `metadata.len()` before reading, and there is no read-only or large-file mode.
- **Elixir angle:** every BEAM crash writes `erl_crash.dump` into the project root (tens to hundreds of MB). It is the first thing a new Elixir user clicks.
- **Iridis area:** `crates/ide-ui/src/editor/mod.rs:108` (`load`), `ide-doc/src/io.rs:110`, `ide-ui/src/workspace_files.rs`.
- **Verdict: Likely.** No guard is visible; the memory and freeze size was not measured, because building ide-ui was not allowed.
- **Proposed tests:**
  - Perf, `perf/e2e.toml` scenario: open a generated 200 MB `erl_crash.dump`-shaped file. Expected: the UI stays responsive (frame budget), and either a large-file prompt appears or RSS stays below a set ceiling. Measure the 50 MB and 500 MB variants.
  - Unit: `load` refuses or streams above a threshold and reports the size.
  - O-01 link: opening `erl_crash.dump` should offer the readable crash-dump view (`ide-output`) instead.
- **Platforms:** all.
- **Severity:** crash or hang.
- **Likelihood:** Medium.

### 6. VSC-05: Several Iridis processes share one recovery directory; a second instance "recovers" the first one's live snapshots

- **Sources:**
  - https://github.com/microsoft/vscode/issues/70006 (unsaved files opened in two windows)
  - https://github.com/microsoft/vscode/issues/16820 (hot exit opened the same backup in two windows)
  - https://github.com/microsoft/vscode/issues/14054 (backups of deleted files)
- **Symptom:**
  - Instance 2 starts while instance 1 has dirty buffers. Instance 2's startup triage moves instance 1's live `.snap` files into `held/` and offers them as crash leftovers.
  - Restore applies instance 1's text to a tab in instance 2, even for a file of another project.
  - Discard deletes the only snapshot. Instance 1's store has `queued == Some(v)` and never rewrites it until the next edit. A crash of instance 1 then loses the unsaved text.
  - Leftovers keep being re-offered after instance 1 saves.
- **Root cause:**
  - `crate::recovery::dir()` is `<data>/recovery`, global (`ide-ui/src/recovery.rs:43`).
  - `triage` treats every snapshot present at start as orphaned.
  - There is one window per process and no single-instance lock or owner PID in the snapshot.
  - `DocStore::tick` skips any document whose version was already snapshotted (`ide-doc/src/store.rs:291`), so a moved-away snapshot is not recreated.
- **Iridis area:** `ide-ui/src/recovery.rs`, `ide-doc/src/recovery.rs`, `ide-doc/src/store.rs`.
- **Verdict: Exposed.** Code reading; not probed.
- **Proposed test:** crate integration in ide-ui recovery tests, then a GUI journey. Linux and macOS.
  - Store A with recovery dir D: edit and tick until a snapshot is written. Then `triage(D)` as instance B would.
  - Expected: A's live snapshot is not held or offered (owner PID plus a liveness or lock check), and A still has a snapshot after B starts.
  - Journey: two Iridis processes on two folders; crash A after B started and B's dialog was dismissed. Expected: A's text is offered on the next start.
- **Severity:** data loss on the Discard-then-crash path; otherwise wrong result.
- **Likelihood:** Medium for the confusing offer, Low for the loss.

### 7. VSC-06: The read and the stamp are separate syscalls: a file caught mid-write is stamped "unchanged", and a later save overwrites the newer content

- **Sources:**
  - https://github.com/microsoft/vscode/issues/102202 (a file looks changed right after opening, from decoding a partial chunk)
  - https://github.com/microsoft/vscode/issues/15749 (dirty-write protection bypassed when the disk changed after the snapshot)
  - https://github.com/microsoft/vscode/issues/22266 (externally changed file not reloaded)
- **Symptom:** an external writer rewrites a file in place (truncate, then write), as `File.write` in `mix format` or a generator does, while Iridis is reading it for a reload or an open.
  - The buffer gets the partial text.
  - The stamp records the *final* length and mtime, so `disk_state` later returns `Unchanged`. The buffer looks clean and in sync.
  - The next edit and save writes the truncated text back with no conflict.
- **Root cause:** `LoadedFile::read` does `fs::read`, then a separate `fs::metadata`. `DiskStamp::of` takes `len` from the metadata, not from the bytes. `disk_state`'s fast path then trusts length and mtime equality, never comparing the hash with the bytes actually held.
- **Iridis area:** `ide-doc/src/io.rs:36,69,110`; the reload path `ide-ui/src/editor/mod.rs` (`reload`, `check_disk`).
- **Verdict: Exposed.** Code reading. The window is small: a large file or a slow writer.
- **Proposed tests:**
  - Unit, `ide-doc/tests/files.rs`: a writer thread truncates and writes 20 MB in 64 KiB chunks while the test calls `LoadedFile::read` in a loop. For every read, `stamp.len == text bytes + BOM` and `stamp.hash == hash(bytes read)`. Then `disk_state` after the writer finishes is `Modified` whenever the read was partial. Linux.
  - The fix to test: stamp from the bytes, and stat before and after the read, retrying on a difference.
- **Severity:** data loss.
- **Likelihood:** Low.

### 8. EXP-02: Expert 0.2.6 breaks on lines with non-ASCII text before the cursor (UTF-16 handling server-side)

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/1068 (0.2.6: completion returns no items when a non-ASCII character precedes the cursor on the line; negotiated `utf-16`)
  - https://github.com/expert-lsp/expert/issues/1021 (hover fails on mixed-script text in comments with Elixir 1.20; open)
  - https://github.com/elixir-lsp/elixir-ls/issues/667 (an emoji crashed ElixirLS's UTF-16 conversion)
- **Symptom:** in code like `x = "é" <> Enum.ra`, or after any emoji or CJK character, completion is silently empty and hover fails. Portuguese, Spanish, French, Polish and Japanese strings and test names are common in Elixir code.
- **Root cause:** server-side position arithmetic. Iridis offers `["utf-8","utf-16"]`; Expert 0.2.6 chooses UTF-16 (ADR 0080). The client's conversion is right: `ide-lsp/src/pos.rs` proptests cover `é`, `中`, `😀` and `𝄞`.
- **Iridis area:** `ide-lsp/src/pos.rs`, `caps.rs`; `ide-ui/src/lsp/providers.rs` (completion is LSP-only, except HEEx).
- **Verdict: Exposed**, through the pinned server. The client side is Covered by the `pos.rs` proptests and `handshake_utf16_definition_and_sync`.
- **Proposed test:** gated Elixir test in `ide-lsp/tests/expert.rs`, all platforms.
  - In a fixture module, request completion at the end of `x = "é" <> Enum.ra` and at `x = ~w(💚) |> Enum.`.
  - Expected: `random/0` and the `Enum` functions are offered. This currently fails on 0.2.6, so mark it known-failing and list it in known limitations until Expert is bumped.
  - Also a hover on a line after `# naïve 中文` in a HEEx comment.
- **Severity:** wrong result.
- **Likelihood:** Medium.

### 9. EXP-03: Engine-internal loops and progress that never ends: start timeout, indexer crash loops, full reindex on every save

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/1057 (hard-coded 6 s engine start timeout on a loaded machine; the indexer runs on and the work-done progress never ends; open)
  - https://github.com/expert-lsp/expert/issues/1032 (an incomplete `else do:` crashes the indexer, causing an endless compile/restart loop; open)
  - https://github.com/expert-lsp/expert/issues/1072 / https://github.com/expert-lsp/expert/issues/1074 (0.2.6: the search index is rebuilt from scratch on every save while the build fails; gitignored folders are indexed)
- **Symptom:**
  - The status shows "Building…" or "Indexing…" forever, or flashes repeatedly.
  - A BEAM pegs cores, while Iridis's own index, Mix jobs and tests compete for the CPU.
  - The LSP process never exits, so Iridis's restart policy never sees a crash.
- **Root cause:** supervisor restarts inside Expert's project node, not visible as an LSP process exit. Also a hard timeout of `@start_timeout 6_000` against Iridis's own warm compile on start (ADR 0311).
- **Iridis area:** `ide-lsp/src/actor.rs` (progress handling, `server_gone`), `ide-ui/src/services.rs` (Expert status), `workspace_warm.rs` (a warm compile at the same time as Expert's engine start).
- **Verdict: Likely.** Iridis cannot fix the server. It can avoid triggering the 6 s timeout (do not start a warm compile while Expert's engine boots), and it can detect "progress begun ≥ N times in M minutes" or "one progress open longer than T" and offer Restart Expert with the log.
- **Proposed tests:**
  - Unit, a fake server in `ide-lsp/src/tests.rs`: send `$/progress` begin with no end for 10 min of fake time. Expected: the session reports `Progress` as stalled, and the UI shows a one-line hint once, not a spinner forever.
  - Fake server: 5 begin/end build cycles in 60 s with no edits. Expected: a "server is looping" event.
  - Gated Elixir test: a fixture file containing an incomplete `else do:` (#1032). Expected: Iridis reports the loop and stays responsive.
  - Perf: start Iridis plus Expert on `fixtures/phoenix` with the warm compile on, on a 4-core VM. Expected: no `start_timeout` in the Expert log.
- **Severity:** hang (CPU and progress).
- **Likelihood:** Medium.

### 10. VSC-07: Very long lines: minified assets, JSON, one-line dumps

- **Sources:**
  - https://github.com/microsoft/vscode/issues/106699 (moving the mouse over long lines took 100% CPU and froze)
  - https://github.com/microsoft/vscode/issues/31551 (OOM searching a file that is one 100 MB line)
  - https://github.com/microsoft/vscode/issues/78698 (the search view froze on a long single line)
- **Symptom:** opening `priv/static/assets/app-<hash>.js` (`mix assets.deploy` minifies it), a large JSON fixture, or a one-line log freezes typing and scrolling. A search hit on such a line renders a huge preview row.
- **Root cause:** layout and shaping of a single multi-MB line. tree-sitter highlighting of long lines. Preview rows built from whole lines.
- **Iridis area:** the gpui-kit editor (outside the repo); `ide-ui/src/search_panel.rs`; `ide-search/src/project/engine.rs` (match lines); `ide-index` parse of a long line (Elixir only).
- **Verdict: Unknown.** There is no long-line guard in ide-ui (grep for `max_line`/`long_line` finds nothing), and the gpui-kit internals were not measured. Search previews clip visually (ADR 0195), but the text is copied whole.
- **Proposed tests:**
  - Perf scenario: open a 5 MB single-line `.js` and a 2 MB single-line `.ex` string literal. Scroll and type at the end. Expected: frame and keystroke budgets hold, with no frame over 100 ms.
  - Unit (ide-search): a match in a 50 MB single line. Expected: the preview snippet is bounded, at most a few KiB.
- **Platforms:** all.
- **Severity:** hang.
- **Likelihood:** Low–Medium.

### 11. VSC-08: Missed or unwatched external changes, with no recheck when the window regains focus

- **Sources:**
  - https://github.com/microsoft/vscode/issues/22266 (an external diff tool's edit was never reloaded; fixed by refreshing editors on focus)
  - https://github.com/microsoft/vscode/issues/85361 (open files under excluded folders stopped updating)
  - https://github.com/microsoft/vscode/issues/160904 (the watcher stopped after git reverted many files at once)
- **Symptom:**
  - A file changed by another program keeps showing its old text: on NFS/SMB/sshfs, a Docker bind mount, `/mnt/c` in WSL, a dependency file under `deps/` opened by go-to-definition and then replaced by `mix deps.update`, or after the watch limit is reached.
  - The conflict check catches it only at save time, so the user reads and edits stale code.
- **Root cause:**
  - There is no `check_disk` on window activation: `observe_window_activation` only reloads trust and git (`ide-ui/src/workspace.rs:630`).
  - On Linux, files outside walked directories get a non-recursive inotify watch on the file itself (`FsWatcher::watch_file`, `ide-fs/src/watch.rs:386`). An atomic replace or a delete-and-recreate (deps update) kills the watch, and it is only re-added when the set of kept paths changes.
- **Iridis area:** `ide-ui/src/workspace.rs`, `ide-ui/src/editor/mod.rs` (`on_disk_changes`, `check_disk`), `ide-fs/src/service.rs:463`, `ide-fs/src/watch.rs`.
- **Verdict: Exposed.**
- **Proposed tests:**
  - Crate integration (ide-fs), Linux: watch an open file outside the tree (`Cmd::Keep`), replace it twice by rename-over. Expected: both changes are reported. Today the second is missed.
  - GUI journey: open `deps/<dep>/lib/x.ex`, replace it externally while the window is unfocused, refocus. Expected: a clean buffer reloads, and a dirty one gets the conflict banner, within 1 s of focus.
- **Severity:** wrong result.
- **Likelihood:** Medium.

### 12. ELS-01: The opened folder is not the Mix root (monorepo, Phoenix app in `backend/`, several Mix projects)

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/364 (no mixfile found at the root; users had to set `projectDir`)
  - https://github.com/elixir-lsp/elixir-ls/issues/1227 (only the first of several Mix projects in one workspace started a server)
  - https://github.com/expert-lsp/expert/issues/534 (endless "fetch deps?" loop for the first project in a monorepo)
- **Symptom:** the user opens `~/code/product/` holding `server/mix.exs` plus a JS front end. Iridis has no project model: no tests, no Mix, no probe. Expert starts in a root with no `mix.exs`; on Windows with mise this loops, see https://github.com/expert-lsp/expert/issues/1024. Most features are silently off.
- **Root cause:** `services.rs:178` looks only at `root.join("mix.exs")`, and Expert is started regardless (`SessionConfig::new(root, …)`).
- **Iridis area:** `ide-ui/src/services.rs`, `ide-mix` project probe, `ide-lsp/src/launch.rs`.
- **Verdict: Exposed**, by design: there is no detection of a nested Mix root.
- **Proposed test:** GUI journey on Linux and macOS: open a folder whose only `mix.exs` is at `server/`. Expected: Iridis offers "Open `server/` as the project", or adopts it (Expert root and probe both `server/`), and does not start Expert in a root without `mix.exs`.
- **Severity:** wrong result.
- **Likelihood:** Medium.

### 13. EXP-04: Format edits computed by a server whose copy of the document is stale garble the buffer

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/83 (formatting destroyed the buffer)
  - https://github.com/expert-lsp/expert/issues/694 (state went stale after small edits; formatting inserted needless parentheses)
  - https://github.com/expert-lsp/expert/issues/309 (`didOpen`/`didChange` were dropped while the engine was not up, so the server worked on old text)
- **Symptom:** Format Document, or format on save, rewrites the file into nonsense: duplicated or missing lines, stray parentheses. With format on save, the garbled text is written to disk. It is undoable, but often noticed late.
- **Root cause:**
  - The server's own text and the client's text diverge (dropped notifications, bugs in its incremental-change application), while the version numbers still match.
  - Iridis applies Expert's edits when the version matches (`workspace_format.rs` docs; `formatting_applies_edits_in_utf16_and_handles_null_and_stale`). There is no check that the formatted text is plausibly the same program.
- **Iridis area:** `ide-ui/src/workspace_format.rs`, `ide-ui/src/editor/format.rs`, `ide-lsp/src/actor.rs` (formatting).
- **Verdict: Likely.** Version staleness is Covered, but desync is not.
- **Proposed tests:**
  - Unit with a fake server (`ide-lsp/src/tests.rs`): answer `textDocument/formatting` with edits computed against a different text, at the right version.
  - Expected: Iridis rejects the result, because the formatted text differs from the buffer in more than whitespace, parentheses and trailing commas, or no longer parses (`ide-index` parse). It falls back to `mix format` and logs "Expert's document copy looks out of sync".
- **Platforms:** all.
- **Severity:** wrong result (buffer corruption, undoable).
- **Likelihood:** Low–Medium.

### 14. VSC-09: Vim normal-mode keys typed with Option (macOS) or AltGr are decoded as Alt plus the base key

- **Sources:**
  - https://github.com/microsoft/vscode/issues/24783 (AltGr read as a different key)
  - https://github.com/microsoft/vscode/issues/149534 (caret, tick, backtick and diaeresis could not be typed)
  - https://github.com/microsoft/vscode/issues/1492 (Cmd-/ broken on a Dvorak layout)
- **Symptom:** on a German, French, Nordic or Spanish Mac layout, `{` is Option+8, `[` is Option+5, `@` is Option+L, and `|`, `\` and `~` also need Option. In Vim normal mode these arrive as `<A-8>` and so on. `{`, `}`, `[[`, `@q`, `~` and `|` do not work, and the key may fall through to the editor and insert text in normal mode. Windows AltGr (Ctrl+Alt) has the same problem.
- **Root cause:** `Key::from_gpui` (`ide-ui/src/vim/keys.rs:143`) uses the base `key` whenever ctrl, alt or cmd is held, ignoring `key_char`. The tests cover only plain keys, Shift and Ctrl.
- **Iridis area:** `ide-ui/src/vim/keys.rs`, `ide-ui/src/editor/vim_keys.rs:161`.
- **Verdict: Likely.** The code path is clear. GPUI's exact modifier report for Option-composed characters was not checked on a Mac.
- **Proposed tests:**
  - Unit in `vim/keys.rs`: `from_gpui("8", Some("{"), alt)` gives `Key::ch('{')` on macOS. On Windows, `from_gpui("q", Some("@"), ctrl+alt)` gives `'@'`. Real Ctrl and Alt mappings without a composed `key_char` stay modifiers.
  - GUI journey on the founder's Mac with the German layout: `}` moves a paragraph, `qa…q@a` replays.
- **Platforms:** macOS and Windows.
- **Severity:** annoyance.
- **Likelihood:** Medium for testers on non-US layouts.

### 15. VSC-10: Replace in Files rewrites closed files with no undo

- **Sources:**
  - https://github.com/microsoft/vscode/issues/20026 (undo did not work after a search-and-replace from the search view; 25 comments)
  - https://github.com/microsoft/vscode/issues/50361 (deleted files appeared in results and could be resurrected by replace)
- **Symptom:** a regex replace across 40 files that was slightly wrong can only be reverted with git, and not at all in an uncommitted or untracked project.
- **Root cause:** `FilePlan::apply_to_disk` writes closed files directly (`search_panel.rs` docs). Only open buffers get an undo step.
- **Iridis area:** `ide-search/src/project/replace.rs`, `ide-ui/src/search_panel.rs`.
- **Verdict: Exposed** (by design). The resurrection case is Covered: `replace_refuses_files_changed_since_the_search`.
- **Proposed test:** crate integration in ide-ui: replace in 3 closed files and 1 open file, then invoke "Undo Replace". Expected: all 4 are restored, conflict-checked, so a file edited since is not overwritten. Alternatively, apply to closed files through hidden documents so that the replace is one global undo step. All platforms.
- **Severity:** wrong result (unrecoverable change).
- **Likelihood:** Low–Medium.

### 16. EXP-05: One malformed item drops the whole LSP message

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/785 (a completion item with `character: -1` made the client fail to deserialize the whole response)
  - https://github.com/expert-lsp/expert/issues/274 (`FunctionClauseError` on a `nil` range in code actions)
  - https://github.com/elixir-lsp/elixir-ls/issues/707 (a crash on a diagnostic range)
- **Symptom:**
  - If one diagnostic in a `publishDiagnostics` has a negative or out-of-range position, a null field or an unknown enum value, the whole notification is ignored. The file keeps its *previous* diagnostics, including ones already fixed.
  - One bad completion item empties the list.
- **Root cause:** `serde_json::from_str::<lsp::PublishDiagnosticsParams>` returns early on failure (`ide-lsp/src/actor.rs:1282`). Typed responses fail as a whole with `LspError::Decode` (`convert.rs:84,222`).
- **Iridis area:** `ide-lsp/src/actor.rs`, `ide-lsp/src/convert.rs`.
- **Verdict: Exposed.**
- **Proposed test:** unit with a fake server: publish 3 diagnostics, one with `"character": -1`.
  - Expected: the 2 good ones replace the old set, and the bad one is clamped or dropped with a log line.
  - Same for a completion list with one bad `textEdit`.
- **Platforms:** all.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 17. ELS-02: The `mix format` fallback ignores `.formatter.exs` `inputs`: format on save reformats files the project excludes

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/275 (the server formatted files the project excludes, including with `inputs: []`)
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/492 (custom `inputs` broke format on save)
  - https://github.com/expert-lsp/expert/issues/453 (the umbrella root's `.formatter.exs` was ignored)
- **Symptom:** saving a vendored, generated or deliberately unformatted file (one outside `inputs`) churns it, producing PR noise that `mix format --check-formatted` would never cause.
- **Root cause:** `crates/ide-mix/elixir/format.exs` asks `Mix.Tasks.Format.formatter_for_file/2` and formats unconditionally. `formatter_for_file` resolves options but does not apply `inputs`. Expert's behaviour is unchecked.
- **Iridis area:** `ide-mix/src/format.rs`, `ide-mix/elixir/format.exs`, `ide-ui/src/workspace_format.rs` (on save).
- **Verdict: Exposed** for format on save, which is off by default. An explicit Format Document arguably may format anyway.
- **Proposed test:** gated Elixir test (`ide-mix/tests`): a project with `inputs: ["lib/**/*.ex"]` and an unformatted `priv/legacy.ex`.
  - Expected: format on save leaves `priv/legacy.ex` unchanged and says why, while an explicit Format Document formats it.
  - Same with `inputs: []`.
- **Platforms:** all.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 18. VSC-11: The same file opens under two paths (symlinked folder, case variant, the server's real path)

- **Sources:**
  - https://github.com/microsoft/vscode/issues/161743 (rename to a case variant not reflected)
  - https://github.com/microsoft/vscode/issues/126746 (trusted folders vs symlinks)
  - https://github.com/microsoft/vscode/issues/112231 (duplicate repositories on UNC paths)
- **Symptom:** two tabs or documents for one inode. Editing one leaves the other stale, and its diagnostics, git marks and breakpoints split. On macOS this happens with `lib/Foo.ex` from a stack trace vs `lib/foo.ex` on disk, or with an Expert definition into a symlinked `lib/shared/` that returns the real path.
- **Root cause:** tabs are matched by `PathBuf` equality (`t.path == path`), and open paths are not canonicalized.
- **Iridis area:** `ide-ui/src/editor/mod.rs` (tab lookup), `ide-lsp/src/uri.rs`, terminal and stack-trace link resolution (`ide-term/src/links.rs`, `ide-suspect`).
- **Verdict: Likely.** The save conflict check prevents silent overwrites.
- **Proposed test:** GUI journey on macOS (case-insensitive APFS) and Linux (symlinked dir): open `lib/foo.ex`, then follow a link to `lib/Foo.ex` and to `<real>/foo.ex` through the symlink. Expected: one tab.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 19. VSC-12: The inotify watch limit is shown only as a transient status notice; the watcher then fails silently

- **Sources:**
  - https://github.com/microsoft/vscode/issues/26878 (source control failed silently when the inotify limit was reached)
  - https://github.com/microsoft/vscode/issues/82427 (a build storm overloaded the watcher)
  - https://github.com/microsoft/vscode/issues/36307 (circular symlinks caused high CPU)
- **Symptom:** in a large tree, or with other tools holding watches (another IDE, Docker Desktop, the Expert file system), new and changed files stop appearing. The user saw one notice for 3 s.
- **Root cause:** `WorkspaceEvent::Warning` goes to `status.notice` (`workspace.rs:985`). There is no persistent indicator, no remedy text and no fallback (polling, or a focus rescan as in VSC-08).
- **Iridis area:** `ide-fs/src/watch.rs:409` (MaxFilesWatch), `ide-fs/src/service.rs`, `ide-ui/src/workspace.rs`.
- **Verdict:**
  - Likely for the silence after the notice.
  - Covered for the storm handling: `storm_of_10k_changes_is_bounded_and_ends_correct`.
  - Immune to symlink loops: the walker does not descend into symlinked directories (`walk.rs:61`).
- **Proposed test:** crate integration on Linux: run with `fs.inotify.max_user_watches` exhausted. In an unprivileged test, fill the limit with a helper that holds watches, or inject a failing watcher. Expected: a persistent "file watching is limited" state the UI can show, plus a periodic or focus-driven rescan.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 20. VSC-13: CRLF files: Enter, paste and snippets insert `\n` and create mixed line endings

- **Sources:**
  - https://github.com/microsoft/vscode/issues/96104 (Stage Selected Ranges converted a whole file's CRLF to LF)
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/169 (the formatter inserted empty lines in CRLF files)
  - https://github.com/microsoft/vscode/issues/23539 (setEOL not undoable)
- **Symptom:** a Windows-authored project, or one with `core.autocrlf=false`, gets mixed endings, and git diffs show whole lines changed.
- **Root cause:** `LineEndings::dominant()` exists (`ide-doc/src/text.rs:84`), but nothing in ide-ui uses it for typed newlines. That is up to the gpui-kit editor, which was not inspected.
- **Covered parts:**
  - Formatting converts with `reformat::with_line_ending` (`ide-mix/src/format.rs:247`).
  - LSP lines treat `\r\n` and a lone `\r` as breaks (`pos.rs` tests).
  - Git staging uses clean conversion: `crlf_bom_and_new_files_stage_by_line`.
- **Iridis area:** gpui-kit input; `ide-ui/src/editor/*`; `ide-doc/src/text.rs`.
- **Verdict: Unknown.**
- **Proposed test:** GUI journey on all platforms: open the CRLF fixture (`PathPlatform.Crlf` in `xtask/src/fixtures.rs:875`), press Enter mid-function, paste a two-line LF snippet, accept a multi-line completion, save. Expected: the file contains no bare `\n`.
- **Severity:** wrong result.
- **Likelihood:** Low (Windows is not in the alpha).

### 21. VSC-14: Temp files left in the project after a crash or kill mid-save; fixed temp names collide across instances

- **Sources:**
  - https://github.com/microsoft/vscode/issues/116600 (save, then quit mid-write)
  - https://github.com/microsoft/vscode/issues/142462 (write locks never cleaned up)
- **Symptom:**
  - `.foo.ex.iridis-save-1234` files appear in the tree and in `git status` after a crash.
  - Two instances replacing in, or editing `mix.exs` of, the same project share `.x.iridis-replace.tmp` or `.mix.exs.iridis-hex.tmp`.
  - Two instances saving settings share `settings.txt.tmp`.
- **Root cause:** temp names next to the target; pid-only uniqueness (`ide-doc`, `ide-git`, generators); no uniqueness at all in `ide-search/replace.rs`, `ide-hex/planner/plan.rs` and `ide-ui/src/settings.rs`. No cleanup of stale `*.iridis-*` files on open.
- **Iridis area:** the writers listed under VSC-02 and VSC-03.
- **Verdict: Exposed.**
- **Proposed tests:**
  - Crash case for `xtask/src/journeys/crash.rs`: SIGKILL Iridis while a 50 MB save is in its write phase. Expected: on the next open the target is intact and no `.*.iridis-*` file is left, because it is cleaned on open, or the temp file is created elsewhere with O_TMPFILE / linkat on Linux.
  - Unit: two `apply_to_disk` calls on one file from two threads. Expected: no interleaved temp file.
- **Severity:** annoyance.
- **Likelihood:** Low–Medium.

### 22. EXP-06: Toolchain changed under a running Expert (a `.tool-versions`/mise edit, an Elixir or OTP upgrade)

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/302 (Expert did not notice a changed Elixir version; only deleting the build helped)
  - https://github.com/expert-lsp/expert/issues/385 (engine BEAMs compiled by another OTP failed to load)
  - https://github.com/expert-lsp/expert/issues/340 (the engine did not start when the project's Elixir was newer than Expert's build)
- **Symptom:** after a switch from 1.19 to 1.20, Mix jobs and tests use the new toolchain while Expert keeps the old engine. The result is bogus diagnostics, "module not available" errors and stale completions until a manual restart.
- **Root cause:** `services.rs` re-resolves the toolchain for the probe when a declaration changes (line 944), but nothing restarts the Expert session with the new `Toolchain`. ADR 0134 lists reprobe triggers only.
- **Iridis area:** `ide-ui/src/services.rs` (reprobe, `restart_expert`), `ide-lsp/src/launch.rs` (env from the resolved toolchain).
- **Verdict: Likely.**
- **Proposed test:** GUI journey or crate integration on Linux: a fixture with `.tool-versions` naming toolchain A (two Elixir versions installed in the test layout). Edit it to name B. Expected: Expert restarts within a few seconds with B's `PATH`, and the status bar says why.
- **Severity:** wrong result.
- **Likelihood:** Low–Medium.

### 23. EXP-07: User environment leaks into Expert and Mix children (`ERL_ROOTDIR`, `ERL_LIBS`, `ERL_AFLAGS`, `MIX_*`, `HEX_*`)

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/664 (an outer `ERL_ROOTDIR` redirected Expert's bundled runtime and crashed its boot)
  - https://github.com/expert-lsp/expert/issues/211 (`MIX_OS_DEPS_COMPILE_PARTITION_COUNT` broke the engine build)
  - https://github.com/elixir-lsp/elixir-ls/issues/1120 (`ELX_ELIXIR_OPTS` not loaded for the debugger)
- **Symptom:** Expert fails to start, or the engine build fails, only for users with such variables in their shell profile. Iridis started from a terminal inherits them; started from the dock it does not. That gives "works from the terminal, not from the dock" and the reverse.
- **Root cause:** `launch.rs` passes the inherited environment plus the toolchain env, and removes only `SHELL`.
- **Iridis area:** `ide-lsp/src/launch.rs:80-110`, `ide-mix/src/run.rs`, `ide-proc` spec env.
- **Verdict: Likely.** Not tested.
- **Proposed test:** gated Elixir test in `ide-lsp/tests/expert.rs`: start Expert with `ERL_ROOTDIR=/nonexistent`, `ERL_LIBS=/tmp/x`, `ERL_AFLAGS="+S 1:1"` and `MIX_OS_DEPS_COMPILE_PARTITION_COUNT=4`. Expected: Ready, or a typed failure naming the variable; never a hang. Linux and macOS.
- **Severity:** crash (the server does not start).
- **Likelihood:** Low.

### 24. ELS-03: Paths with spaces or non-ASCII characters (project path, home, Hex and Mix caches)

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/1058 (whitespace in the home path broke the rebar3 dependency compile; an Elixir fix followed)
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/429 (Windows `D:\Elixir …` was not recognized as a command)
  - https://github.com/microsoft/vscode/issues/81158 (a repo was not detected when the root folder ended in a space)
- **Symptom:** deps fail to compile, or Expert, the helper or tests fail to start, for a project under `~/My Projects/` or a user named `José`.
- **Root cause:** shell and `.bat` quoting in launchers and in Mix (rebar3 command lines).
- **Iridis area:**
  - `ide-proc` command building: `.bat` resolution in `bare_names_resolve_bat_and_exe`.
  - `ide-runtime/src/helper/launch.rs` (handles spaces), `ide-exunit` runner, `ide-mix/src/format.rs` (`-e` code is restricted for `cmd.exe`), `ide-lsp/src/launch.rs`.
  - Iridis's own installs go to `~/.elixir-install`, with no space.
- **Verdict: Unknown.** Some handling is visible, but there is no end-to-end test with a space and non-ASCII in the project path.
- **Proposed test:** gated Elixir test: copy `fixtures/library` to `<tmp>/dir with space/naïve 中文/`. Run deps.get and compile through the job queue, run one test via `ide-exunit`, start Expert, format a file. Expected: all succeed. Linux and macOS now, Windows later.
- **Severity:** crash (the feature does not start).
- **Likelihood:** Low–Medium. macOS users often keep code in iCloud or Dropbox folders with spaces.

### 25. VSC-15: Session and settings files lose updates across concurrent instances

- **Sources:**
  - https://github.com/microsoft/vscode/issues/70006 and https://github.com/microsoft/vscode/issues/16957 (two instances fighting over shared state)
  - https://github.com/microsoft/vscode/issues/1762 (an auto-save setting was lost)
- **Symptom:** a setting toggled in one window is reverted by the other window's next settings write. `last.json` names whichever folder closed last.
- **Root cause:** `Settings::update` is a read-modify-write per process with no lock. `settings.txt.tmp` is shared. Sessions are per root, which is fine, but `last.json` and settings are global.
- **Iridis area:** `ide-ui/src/settings.rs`, `ide-fs/src/session.rs`.
- **Verdict: Exposed.**
- **Proposed test:** unit: two threads each call `Settings::update` 100 times, toggling different keys. Expected: both keys end as the last value each thread set. All platforms.
- **Severity:** annoyance.
- **Likelihood:** Low–Medium.

### 26. ELS-04: The debugger's second session, and debugging a big Phoenix request

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/397 (the debugger ran once, then failed silently on later attempts)
  - https://github.com/elixir-lsp/elixir-ls/issues/1017 (10 GB+ memory during Phoenix debugging with `:int`)
  - https://github.com/elixir-lsp/elixir-ls/issues/158 (the debugger broke on certain Elixir versions)
- **Symptom:** a second debug run fails or hangs; memory explodes while stepping through Ecto queries.
- **Root cause:** in ElixirLS, `:int` interpretation of large modules and leftover state from a previous session.
- **Iridis area:** `ide-debug` (own on-demand instrumentation agent; `:int` fallback is DBG-12 and not in the alpha), `ide-runtime`, `helper/src`.
- **Verdict:** Immune to the `:int` memory class, by design. Unknown for repeated sessions and for the size of call-history recording.
- **Proposed tests:**
  - Gated Elixir test (`ide-debug/tests`): start, hit a breakpoint and stop a debug session 5 times in a row on `fixtures/phoenix`. Expected: every run stops at the breakpoint, and no node, port or process is left (use `ide-proc` checks).
  - Soak: debug the Phoenix index page with call history on for 200 requests. Expected: helper and IDE RSS stay bounded.
- **Severity:** hang.
- **Likelihood:** Low–Medium.

### 27. EXP-08: Expert disk and memory growth over time (old engine builds per version, startup spikes, burst edits)

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/802 (old Expert data is never removed; open)
  - https://github.com/expert-lsp/expert/issues/862 (memory spike on startup in a large project)
  - https://github.com/expert-lsp/expert/issues/893 (100 GB+ during burst multi-file edits; a GenLSP leak)
- **Symptom:**
  - `~/.cache/iridis/expert` and Expert's own caches grow by hundreds of MB per Elixir/OTP pair and per Expert version.
  - RAM spikes during the first index.
  - A rename refactor across 50 files balloons the BEAM.
- **Root cause:** server-side caching and leaks.
- **Iridis area:** `ide-lsp/src/provision.rs` (cache root and versions), `ide-refactor` (multi-file edits sent to Expert), the soak journey (`xtask/src/journeys/soak.rs`, `smaps.rs`).
- **Verdict: Likely.** The soak measures Iridis; `ide-lsp/tests/expert.rs` has `group_rss_mib`, but there is no burst-edit bound.
- **Proposed tests:**
  - Perf: apply a C-19 rename that touches 50 files in `fixtures/phoenix`, three times. Expected: the Expert process group's RSS returns to within 1.5× its pre-rename value within 60 s.
  - Unit (provision): after a version bump, older Expert installs are listed for cleanup.
- **Severity:** hang (swap) or annoyance (disk).
- **Likelihood:** Low–Medium.

### 28. VSC-16: Network or removable volume disappears while files are open

- **Sources:**
  - https://github.com/microsoft/vscode/issues/136673 (losing the network during a blackout closed all open network files)
  - https://github.com/microsoft/vscode/issues/10890 (files closed when a network drive went away)
  - https://github.com/microsoft/vscode/issues/106879 (macOS crash using `fs.watch` on network drives)
- **Symptom:** tabs close or are marked deleted. On reconnect the files do not come back, and a dirty buffer saved "anyway" recreates the file at a dead path.
- **Root cause:** a mass `Removed` event or an unreadable root is treated as deletions.
- **Iridis area:** `ide-fs/src/service.rs` (root unreadable warning), `ide-ui/src/editor/mod.rs` (deleted marking, "Save Anyway").
- **Verdict: Likely Covered by design.** Tabs are marked `deleted` rather than closed, and the root warning exists. Reconnect is untested.
- **Proposed test:** crate integration on Linux, using a bind mount or `unshare` if available, otherwise move the root away and back: open 3 files and make one dirty. Remove the root, then restore it. Expected: tabs stay open, dirty text is kept, and after the root returns the marks clear with no spurious conflict.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 29. VSC-17: Hot-exit backup restored over a file that changed on disk meanwhile

- **Sources:**
  - https://github.com/microsoft/vscode/issues/15749 (restoring a backup bypassed the check against files changed on disk since)
  - https://github.com/microsoft/vscode/issues/121347 (garbled characters after restoring from backup)
  - https://github.com/microsoft/vscode/issues/24185 (encoding changed after hot exit)
- **Symptom:** after a restart, the restored dirty text overwrites another program's newer change on the next save.
- **Root cause:** the backup lacked the disk stamp, or its encoding.
- **Iridis area:** `ide-doc/src/recovery.rs` (header has `disk` stamp, `encoding`, exact bytes), `ide-ui/src/recovery.rs` (`Offer.disk_changed`; restore is an undoable edit).
- **Verdict: Covered** in part: `crash_then_restore_exact_unsaved_text`, `round_trip_is_byte_identical` and `header_round_trip`. The `disk_changed` UI path has no named test.
- **Proposed test:** crate integration: snapshot, change the file on disk, triage, then restore. Expected: the offer says "changed on disk", the restored tab is dirty, and the first save raises the conflict prompt instead of overwriting. All platforms.
- **Severity:** data loss.
- **Likelihood:** Low (covered).

### 30. ELS-05: The formatter needs plugins and deps that are not compiled or fetched, or run in the wrong `MIX_ENV`

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/660 (format plugins; plugins declared `only: :dev` failed under the server's test env)
  - https://github.com/elixir-lsp/elixir-ls/issues/526 (`.formatter.exs` was not respected while the project was compiling; 48 reactions)
  - https://github.com/elixir-lsp/elixir-ls/issues/1110 (LiveView projects could not be formatted)
- **Symptom:** HEEx and Tailwind plugins are silently not applied, or formatting fails until a compile.
- **Iridis area:** `ide-mix/src/format.rs` (`MIX_ENV` defaults to `dev`; the runner never compiles, and explains a missing plugin), `workspace_format.rs` (Expert first, then the runner).
- **Verdict: Covered.** Formatter tests are in `ide-lsp/tests/format.rs` and `ide-mix` format tests. The no-`_build` case is a documented known limitation (F-03a).
- **Proposed test:** gated test on all platforms, if missing: a project with `{:tailwind_formatter, only: :dev}`, environment `MIX_ENV=test`. Expected: the plugin is used, with the env passed to the runner being `dev`.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 31. ELS-06: GUI launch lacks the terminal's `PATH`; version managers; noise in the shell output

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/174 (macOS "Restored session" text was captured as part of `PATH`)
  - https://github.com/elixir-lsp/elixir-ls/issues/1157 (asdf search should be optional; Nix users)
  - https://github.com/elixir-lsp/elixir-ls/issues/967 (rtx plus fish failed to launch)
- **Iridis area:** `ide-mix/src/toolchain.rs` (static mise/asdf resolution first; login shell only as a fallback, with `__IRIDIS_PATH__` markers), `ide-toolchain`.
- **Verdict: Covered:**
  - `mise_declaration_resolves_install_dirs_statically`, `asdf_shim_on_path_is_resolved_statically`, `nearest_wins_and_mise_beats_tool_versions` and `mise_project`.
  - The markers make the PATH capture immune to rc-file noise.
- **Proposed test:** unit, macOS and Linux: login-shell output with text before and after the markers, and a fish `PATH` list. Expected: the parsed `PATH` is exact.
- **Severity:** crash (no toolchain).
- **Likelihood:** Low.

### 32. ELS-07: The language server or app keeps running after the IDE dies; killed tasks keep their ports

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/1154 (the server was not killed when the editor died)
  - https://github.com/elixir-lsp/elixir-ls/issues/1237 (a runaway background `erl`)
  - https://github.com/microsoft/vscode/issues/242891 (killed tasks keep running and hold ports)
- **Iridis area:** `ide-proc` (process groups, Windows job objects, the Unix reaper `sys/unix/reaper.rs`).
- **Verdict: Covered:**
  - `drop_kills_the_tree`, `grandchildren_are_stopped`, `zero_grace_is_forced` and `phoenix_server_with_watchers_leaves_no_owned_processes`.
  - `ide-lsp/tests/expert.rs` `group_alive`, and `xtask/src/journeys/crash.rs`.
- **Proposed test:** extend the crash journey with SIGKILL of the IDE while Expert, `iex -S mix phx.server` and a test run are alive. Expected: no owned PIDs after 5 s, and port 4000 free. Linux and macOS.
- **Severity:** annoyance (ports held, CPU).
- **Likelihood:** Low.

### 33. EXP-09: Server crash and restart: open documents not replayed, `{:erpc, :noconnection}`

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/59 (every request failed with `{:erpc, :noconnection}`)
  - https://github.com/expert-lsp/expert/issues/309 (changes dropped while the engine was starting)
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/399 (Content-Length header errors)
- **Iridis area:** `ide-lsp/src/actor.rs` (`server_gone`, restart policy, reopen), `transport.rs`.
- **Verdict: Covered:** `crash_mid_request_restarts_and_reopens`, `gives_up_after_repeated_crashes_and_restarts_on_request` and `restart_policy_delays`. Framing is tested in `transport.rs`.
- **Proposed test:** unit: the server prints non-JSON-RPC text to stdout (an rc file or a `Mix.shell` echo) before the first header. Expected: it is skipped with a log line, not counted as a crash. All platforms.
- **Severity:** crash.
- **Likelihood:** Low.

### 34. EXP-10: Stale or out-of-order diagnostics (version handling)

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/1024 (published diagnostics discarded because of a wrong file version)
  - https://github.com/expert-lsp/expert/issues/110 (reordering letters produced false diagnostics)
  - https://github.com/expert-lsp/expert/issues/732 (error sets differ between change and save)
- **Iridis area:** `ide-lsp/src/actor.rs:1289` (drops publishes older than the document), `editor/lsp_sync.rs` (diagnostics follow edits).
- **Verdict: Covered:** `timeout_diagnostics_progress_and_server_requests`, `stale_and_superseded_requests`.
- **Proposed test:** unit: a publish at version N−1 after didChange N, then a publish at N with an empty list. Expected: the first is dropped and the second clears. Also a publish with no version at all: it is accepted but marked unversioned. All platforms.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 35. EXP-11: Server-to-client requests that block or wedge the server

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/904 (the server stopped responding after a client rejected `client/registerCapability`)
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/345 (a race on `projectDir` and configuration)
  - https://github.com/elixir-lsp/elixir-ls/issues/1158 (a configuration race crashed Dialyzer)
- **Iridis area:** `ide-lsp/src/actor.rs:1235` (`server_request`: Null for register, unregister and progress create; settings for configuration; a MethodNotFound error for others).
- **Verdict: Covered:** `timeout_diagnostics_progress_and_server_requests`; settings are sent once (ADR 0082).
- **Proposed test:** unit: a `workspace/configuration` request arriving before `initialized` completes. Expected: answered with the settings, with no duplicate `didChangeConfiguration`. All platforms.
- **Severity:** hang.
- **Likelihood:** Low.

### 36. EXP-12: Non-UTF-8 locale and toolchain warnings breaking the server's runtime detection

- **Sources:**
  - https://github.com/expert-lsp/expert/issues/176 (hostname errors at startup)
  - Iridis ADR 0240, written against Expert 0.2.6
  - https://github.com/expert-lsp/expert/issues/447 (the default Logger handler could not be attached)
- **Iridis area:** `ide-lsp/src/launch.rs` (`utf8_env`).
- **Verdict: Covered:** `non_utf8_locale` in `ide-lsp/tests/expert.rs`.
- **Proposed test:** none new. Keep it in the Expert-bump checklist.
- **Severity:** crash.
- **Likelihood:** Low.

### 37. ELS-08: Test running: doctests, generated tests, shared lines, several modules per file, Windows separators, `MIX_ENV` leaking in

- **Sources:**
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/291 (the Testing tab errored on `doctest`)
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/400 (on Windows a `\` path made `mix test` select nothing and pass)
  - https://github.com/elixir-lsp/vscode-elixir-ls/issues/316 (a devcontainer `MIX_ENV=dev` broke test lenses)
- **Iridis area:** `ide-exunit/src/target.rs` (`relative_slash`; doctest, generated and shared-line filters), `runner.rs:233` (`MIX_ENV=test`), the structured formatter (per-test `NotRun`).
- **Verdict: Covered:** `ide-exunit/tests/elixir.rs` and `phase_d.rs`. Forward slashes are always used, and an unrun target shows NotRun, not green.
- **Proposed test:** unit: a target command for a test in `test\\nested\\a_test.exs` built on Windows. Expected: `test/nested/a_test.exs:12`. Gated: run with `MIX_ENV=dev` in the IDE's own environment. Expected: the tests still run.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 38. ELS-09: Umbrella apps: diagnostics, format config and test routing per app

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/512 (compile errors not shown in an umbrella)
  - https://github.com/elixir-lsp/elixir-ls/issues/59 (Dialyzer warnings in umbrellas)
  - https://github.com/expert-lsp/expert/issues/453 (the umbrella root's `.formatter.exs` was ignored)
- **Iridis area:** `fixtures/umbrella`; `ide-exunit` (`failed_only` routes `apps/<app>`); `ide-mix` format (`subdirectories`).
- **Verdict: Likely Covered**, through the umbrella fixture tests in ide-exunit and ide-mix.
- **Proposed test:** gated: format `apps/a/lib/x.ex` when only the root has `.formatter.exs`. Expected: the root's `line_length` applies. All platforms.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 39. ELS-10: Dialyzer PLT build failures: unwritable OTP dir, concurrent builds, a stale PLT after an OTP change

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/887 ("Unable to build dialyzer PLT"; the cause was permissions on the OTP install)
  - https://github.com/elixir-lsp/elixir-ls/issues/1158 (the Dialyzer task crashed from a settings race)
  - https://github.com/elixir-lsp/elixir-ls/issues/295 (Dialyzer was never triggered)
- **Iridis area:** `ide-mix` lint and Dialyzer (C-22, ADR 0833: PLT and progress), `ide-ui/src/workspace_lint.rs` ("already running" guard).
- **Verdict: Unknown.** Where the PLT lives and its error message were not checked.
- **Proposed test:** gated: with the OTP root read-only (an Iridis-installed toolchain made 0555), run Dialyzer. Expected: the PLT goes to a user cache path, or an actionable error names the directory. Linux.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 40. ELS-11: Mix state reused inside one VM (compile-time apps, deps not recompiled)

- **Sources:**
  - https://github.com/elixir-lsp/elixir-ls/issues/1083 (a compile-time YAML application broke after a Mix project reset)
  - https://github.com/elixir-lsp/elixir-ls/issues/688 (deps not consistently recompiled after an update)
  - https://github.com/elixir-lsp/elixir-ls/issues/239 (`__phoenix_recompile__?` caused repeated recompiles)
- **Iridis area:** `ide-mix` runs real `mix` processes through the job queue.
- **Verdict: Immune** for Iridis's own Mix work, because each job is a fresh VM. Expert's engine still reuses Mix state (EXP-03).
- **Proposed test:** none.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 41. VSC-18: Git: hooks, locale, prompts, signing, line endings, odd paths

- **Sources:**
  - https://github.com/microsoft/vscode/issues/189924 (a forced `en_US.UTF-8` locale broke commit hooks in containers)
  - https://github.com/microsoft/vscode/issues/130415 (gpg failed to sign)
  - https://github.com/microsoft/vscode/issues/57488 (ssh-agent / askpass problems)
  - https://github.com/microsoft/vscode/issues/96104 (staging ranges clobbered CRLF)
- **Iridis area:** `ide-git/src/cli.rs` (`LC_ALL=C` on reads only, `GIT_TERMINAL_PROMPT=0`, `GIT_EDITOR=:`, timeouts, `--literal-pathspecs`, `-z`, an empty hooks dir when untrusted), `write.rs` (`hash-object --path` clean conversion).
- **Verdict: Covered:** `signing_failures_and_hangs_are_reported`, `untrusted_commits_run_no_hooks_and_no_repository_programs`, `crlf_bom_and_new_files_stage_by_line`. Immune to the locale class.
- **Proposed test:** gated: a repo whose root ends in a space and contains `naïve.ex`, with `core.quotepath=true`. Expected: status, blame and stage all work. A multi-line amend keeps blank lines and `#` lines. Linux and macOS.
- **Severity:** hang.
- **Likelihood:** Low.

### 42. VSC-19: Git "Discard" deletes untracked work

- **Sources:** https://github.com/microsoft/vscode/issues/32459 ("Discard All Changes" considered harmful; users lost untracked files).
- **Iridis area:** `ide-ui/src/workspace_git_ops.rs` (the confirmation names deletions of untracked files), `ide-git/src/write.rs` (`git clean -f -d`).
- **Verdict: Covered** by an explicit confirmation. The deletion is permanent, with no trash.
- **Proposed test:** GUI journey: Discard on a selection with 1 untracked and 2 modified files. Expected: the prompt says "delete 1 untracked", and Cancel leaves everything as it was. Optionally move untracked files to the OS trash.
- **Severity:** data loss.
- **Likelihood:** Low.

### 43. VSC-20: Search: binary files, gitignore parity, deleted files, very long paths

- **Sources:**
  - https://github.com/microsoft/vscode/issues/24677 (`search.exclude` sometimes ignored)
  - https://github.com/microsoft/vscode/issues/116303 (no results in files with very long paths unless they were open)
  - https://github.com/microsoft/vscode/issues/50361 (deleted files in results)
- **Iridis area:** `ide-search/src/project/engine.rs` (NUL in the first 8 KiB means binary; overlays of open docs), `ide-fs/src/ignore.rs`.
- **Verdict: Covered:** `ide-fs/tests/ignore_parity.rs`, `replace_refuses_files_changed_since_the_search`, `replace_in_buffers_checks_the_version`.
- **Proposed test:** unit: a UTF-16LE text file (NULs) and a file at a path longer than 260 characters on Windows. Expected: the first is reported as skipped-binary, with a count shown; the second is found.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 44. VSC-21: Terminal: resize reflow, wide characters, copy across wrapped lines, binary floods

- **Sources:**
  - https://github.com/microsoft/vscode/issues/134448 (text lost when maximizing the terminal)
  - https://github.com/microsoft/vscode/issues/193131 (copying added line breaks where text wrapped)
  - https://github.com/microsoft/vscode/issues/108317 (`cat` of a binary file froze the terminal at 100% CPU)
- **Iridis area:** `ide-term` (`alacritty_terminal`; `selection_to_string`; the damage-based frame).
- **Verdict: Covered:** `resize_reflows_the_primary_screen`, `wide_and_combining_characters_keep_the_grid`, `selection_copies_text_across_rows_and_words`, `scrollback_is_bounded_and_truncation_is_counted`. Binary-flood throughput is Unknown.
- **Proposed test:** perf: `head -c 50M /dev/urandom` in a TERMINAL tab. Expected: the UI keeps its frame budget, Ctrl+C works within 200 ms, and RSS growth is bounded by the scrollback. Linux and macOS.
- **Severity:** hang.
- **Likelihood:** Low.

### 45. VSC-22: Windows ConPTY: first input lost, `cls`, killing tasks

- **Sources:**
  - https://github.com/microsoft/vscode/issues/243584 (the first input was ignored on pwsh under ConPTY)
  - https://github.com/microsoft/vscode/issues/72708 (`cls` did not clear under ConPTY)
  - https://github.com/microsoft/vscode/issues/123056 (a native exception launching ConPTY: resource busy)
- **Iridis area:** `ide-term/src/session.rs`, `ide-proc` PTY on Windows.
- **Verdict: Unknown.** Windows is not checked in the alpha.
- **Proposed test:** for the Windows pass: `pty_echo_resize_and_interrupt` on Windows, plus "type immediately after spawn". Expected: the first keystroke arrives.
- **Severity:** annoyance.
- **Likelihood:** Low (not in the alpha).

### 46. VSC-23: Case-only renames on case-insensitive file systems

- **Sources:** https://github.com/microsoft/vscode/issues/161743 (renaming twice to a case variant was not reflected); https://github.com/microsoft/vscode/issues/16591 (Mac can be case-sensitive).
- **Iridis area:** `ide-fs/src/ops.rs:97` (`case_only` and `same_file`, then a plain rename).
- **Verdict: Covered** in code; only `create_rename_delete` is tested.
- **Proposed test:** unit on macOS: rename `foo.ex` to `Foo.ex` and back with the file open. Expected: the tab follows both times, and the watcher pairs the rename.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 47. VSC-24: Workspace trust vs symlinked folders

- **Sources:** https://github.com/microsoft/vscode/issues/126746 (trusted folders handled symlinks inconsistently with Open Folder); https://github.com/microsoft/vscode/issues/161362 (stuck in Restricted Mode).
- **Iridis area:** `ide-ui/src/trust.rs` (canonical lookups), `paths::canonical`.
- **Verdict: Covered:** `trust_revoke_reload_and_damaged_store`, plus canonicalization.
- **Proposed test:** unit: trust `/real/proj`, open via `/link/proj`. Expected: trusted. Revoke via the link. Expected: revoked for both. Linux and macOS.
- **Severity:** wrong result.
- **Likelihood:** Low.

### 48. VSC-25: Non-UTF-8 and BOM files: truncation and garbling at chunk boundaries; encoding lost on undo or restore

- **Sources:**
  - https://github.com/microsoft/vscode/issues/101856 (GB2312 files truncated at 64 KiB boundaries)
  - https://github.com/microsoft/vscode/issues/259409 (data loss when undo crossed an encoding change)
  - https://github.com/microsoft/vscode/issues/148025 (UTF-8 BOM files did not open as UTF-8)
- **Iridis area:** `ide-doc/src/io.rs` (one `fs::read`, whole-buffer validation; a lossy decode opens read-only; BOM kept).
- **Verdict: Immune / Covered:** `non_utf8_opens_read_only_and_is_never_written`, `round_trip_is_byte_identical`, `decode_bom_and_lossy`. The residual annoyance: Latin-1 legacy files cannot be edited at all.
- **Proposed test:** none new. Optionally a "Reopen with Encoding" ticket later.
- **Severity:** data loss.
- **Likelihood:** Low (immune).

### 49. VSC-26: Untitled buffers lost on update or restart

- **Sources:**
  - https://github.com/microsoft/vscode/issues/69972 (an update removed text from unsaved untitled files; 49 comments)
  - https://github.com/microsoft/vscode/issues/114022 (dirty files empty, backups folder empty)
  - https://github.com/microsoft/vscode/issues/87156 (losing unsaved files in a workspace)
- **Iridis area:** `ide-ui/src/recovery.rs:126`, `editor/mod.rs:2130` (untitled snapshots kept but not offered, because there are no untitled tabs yet).
- **Verdict: Immune for now**, since the UI has no untitled tabs. It becomes Exposed the day they land: the snapshots exist but are never offered.
- **Proposed test:** when untitled tabs land, a crash journey: type in an untitled tab, SIGKILL, restart. Expected: the text is offered.
- **Severity:** data loss.
- **Likelihood:** Low (not yet reachable).

### 50. VSC-27: IME composition, dead keys and emoji input in the editor and in Vim mode

- **Sources:**
  - https://github.com/microsoft/vscode/issues/24981 (Backspace during CJK IME conversion erased the wrong character)
  - https://github.com/microsoft/vscode/issues/338128 (Windows emoji panel input not registering)
  - https://github.com/microsoft/vscode/issues/112621 (an input box froze when typing CJK)
- **Iridis area:** gpui-kit input (outside the repo); `ide-ui/src/editor/vim_keys.rs` (the keystroke interceptor runs before the input handler).
- **Verdict: Unknown.**
- **Proposed test:** GUI journey on macOS with the US-International layout (dead `'` + `e` gives `é`) and the macOS emoji picker, in insert mode and in a plain editor. Expected: `é` and `😀` are inserted once; normal mode does not see the dead-key prefix as a command.
- **Severity:** annoyance.
- **Likelihood:** Low.

---

## Issues scanned and read

- **Titles scanned (deduplicated: about 1,050):**
  - elixir-ls: 179, the most-commented issues of all states.
  - vscode-elixir-ls: 219.
  - expert: 148 by comments, 92 labelled bug, and about 95 recent ones.
  - vscode: 395, from 16 bug area labels at 25 each.
  - vscode: 80, from 8 targeted searches.
- **Opened and read** (condensed body plus the last three comments): 132.
  - Expert: 40, including #1066 in full, PR #1067's diff, and the 0.2.6 sources of `build/project.ex` and `build/state.ex`.
  - ElixirLS: 23.
  - vscode-elixir-ls: 15.
  - vscode: 54.
