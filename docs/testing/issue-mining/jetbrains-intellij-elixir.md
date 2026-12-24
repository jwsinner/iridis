# Issue mining, phase 1: bug classes from JetBrains and intellij-elixir, checked against Iridis

Repo state: `the repo`, main at 57e9064, untouched. The probes ran in a scratch crate with a path dependency on `ide-doc` (a scratch probe (`probe/src/main.rs`), Linux ext4) and a scratch Mix project (a scratch probe (`ex/names`), OTP 29 / Elixir 1.20.5, `HEX_OFFLINE=1`).

**What was scanned.** 1,068 YouTrack titles (IJPL and IDEA: top votes overall, plus about 45 topic queries covering VFS, external changes, local history, undo, encodings, line separators, large files, soft wrap, processes, environment, test runner, breakpoints, git index.lock, hooks, submodules, worktrees, terminal, Safe Mode, keyboard layouts, freezes, corruption, settings, Find in Files and excluded folders). About 600 intellij-elixir issue titles (open and closed, sorted by comment count; GitHub search was not available to this token, so the list API was used). **Read in full:** 77 YouTrack issues and 72 intellij-elixir issues (149 in total).

**Severity:** data loss > crash > hang > wrong result > annoyance. **Likelihood** is how likely it is to hit 5–10 alpha testers on Iridis as it stands, so a Covered or Immune class gets a low likelihood. **Order:** severity × likelihood (data loss 5, crash 4, hang 3, wrong result 2, annoyance 1; likelihood H 3, M 2, L 1). Ties go to the stronger verdict.

**Sources:** the first source of each class was read in full. Some second and third sources were grouped with it by title, as the same failure seen elsewhere.

**Verdicts:** Exposed (the preconditions are in the code, or a probe reproduced it), Likely, Covered (the test is named), Immune (with the reason), Unknown.

---

## JB-01: A save that fails part-way destroys the file on disk
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-251614 · https://youtrack.jetbrains.com/issue/IJPL-78868 · https://youtrack.jetbrains.com/issue/IJPL-3170
- **Symptom:** a save fails (disk full, quota, file-size limit, I/O error). The IDE reports the failure or says nothing, and the file on disk is now empty or half-written. In the JetBrains reports, changes were lost and temp files were left behind.
- **Root cause:** the "safe write" path falls back to writing the target in place. In Iridis the fallback runs after *any* error, including a failed write of the temporary file, so it truncates the original and then hits the same error.
- **Iridis:** `crates/ide-doc/src/io.rs` `write_atomic` (lines 358–389) for editor saves. The same pattern is in `crates/ide-fs/src/stamp.rs:139`, `crates/ide-search/src/project/replace.rs:456` (Replace in Files, for files *not open in an editor*, so no buffer holds the text), `crates/ide-hex/src/planner/plan.rs:286` (edits to `mix.exs`) and `crates/ide-mix/src/generators/changes.rs:153`. Correct versions exist in `crates/ide-git/src/write.rs:388` (no in-place fallback) and `crates/ide-index/src/depcache/mod.rs:936`.
- **Verdict: Exposed, reproduced.** Probe 4: a 50,000-byte file, a 150,000-byte buffer, `RLIMIT_FSIZE` = 80,000. `save()` returned an error, the buffer stayed dirty, and the original was gone: the disk held the first 80,000 bytes of the *new* text. For Replace in Files and the Hex `mix.exs` edit there is no dirty buffer to fall back on. The host disk is at 93%.
- **Proposed tests:**
  - *unit* (ide-doc, ide-fs, ide-search, ide-hex, ide-mix; Unix): set `RLIMIT_FSIZE` below the new size (with SIGXFSZ ignored) and save over a smaller original. Expect `Err` and the original bytes unchanged. Repeat with the temp file's directory made read-only: the in-place write is allowed only when the rename itself was refused.
  - *unit* (Windows): the target is held open without `FILE_SHARE_DELETE`. Expect the in-place fallback to run and write the full content.
  - *crate integration* (ide-search): `ReplacePlan::apply_to_disk` on a 5-file plan with the size limit set. Expect every file either fully replaced or untouched, and the conflicts listed.
- **Severity:** data loss · **Likelihood:** M (disk full, quotas, NAS). Score 10.

## JB-02: Two saves of one document in flight share one temp file
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-258065 · https://youtrack.jetbrains.com/issue/IJPL-90140 · https://youtrack.jetbrains.com/issue/IJPL-175871
- **Symptom:** the IDE mistakes its own write for someone else's. Saves race, the file on disk is older than the buffer, or the save is vetoed.
- **Root cause:** overlapping writes of the same file are not serialised, and stamps go stale between them.
- **Iridis:** `temp_path()` in `crates/ide-doc/src/io.rs:344` is `.<name>.iridis-save-<pid>`: one name per file per process. `Editors::save` (`crates/ide-ui/src/editor/mod.rs:1573`) pushes onto `saving` without checking for a save already in flight. `save_all_now` (line 2042, run before every Mix job or test run) saves dirty tabs synchronously while a background save may still be running. A second Cmd-S on a large file does the same.
- **Verdict: Exposed, reproduced.** Probe 3: job 1 saves a 200 KB buffer and job 2 a 2-byte one, run concurrently, 300 times. In **300/300** runs the disk ended with the *older* version. Job 2 truncated the shared temp inode, wrote and renamed it; job 1 kept writing into that inode, its rename then failed with ENOENT, and the JB-01 in-place fallback wrote the old text. In the UI the tab turns dirty again, but a test run started by `save_all_now` reads stale or torn text. If finishes are recorded in the other order, the buffer looks clean while the disk holds old text.
- **Proposed tests:**
  - *unit* (ide-doc, all platforms): two `SaveJob`s for the same path on two threads, 500 iterations with different sizes. Expect the disk to hold one complete version, the newest one once both finish in order, and `check_disk` to agree with the stamp `finish_save` kept. Fix with unique temp names (pid plus counter, as depcache does) and serialised saves per document.
  - *GUI journey* (Linux, macOS): type, press Cmd-S, and start Run Test in the same frame on a 5 MB file. Expect the test process to read the new text (check it with a marker the test prints) and the tab to end clean.
- **Severity:** data loss / wrong result · **Likelihood:** M. Score 10.

## JB-03: A second Iridis process claims the first one's live recovery snapshots
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-160882 · https://youtrack.jetbrains.com/issue/IJPL-8459 · https://youtrack.jetbrains.com/issue/IJPL-251529
- **Symptom:** two IDE processes share state (lock files, caches, settings) and get in each other's way. JetBrains adds a lock and a "process is still running" check.
- **Root cause:** per-user state with no owner or liveness check.
- **Iridis:** `crates/ide-ui/src/recovery.rs` `triage()` (line 65) runs at every start. It moves every snapshot in `<data>/recovery/` that differs from disk into `held/` and offers it to the user. Snapshots carry no owner pid, and their name is xxh3 of the path (`crates/ide-doc/src/recovery.rs`). `crates/ide-ui/src/main.rs` has no single-instance lock. Running `iridis .` in a second terminal (likely for the Neovim tester) moves A's live snapshots into B's dialog. A's later save deletes only its *new* snapshot, so the held copy outlives it and is offered again at the next start. Two processes editing the same file also write the same snapshot name.
- **Verdict: Exposed** (code). Restoring is an undoable edit and the offer says when the disk changed, but "Restore, then save" puts old text back.
- **Proposed tests:**
  - *crash case* (xtask, Linux): start app A, make one file dirty, wait for the snapshot, start app B on another folder. Expect B to offer nothing from A. Then save in A and restart B: still nothing.
  - *unit* (ide-ui `recovery::triage`): a snapshot whose header names a live pid, or which sits under a held lock, is skipped.
- **Severity:** data loss · **Likelihood:** L–M. Score 7.5.

## JB-04: A same-length external change hidden by an equal mtime on coarse file systems
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-258065 · https://youtrack.jetbrains.com/issue/IJPL-40989
- **Symptom:** an external change made just before or after an IDE write is missed, and the IDE then saves over it.
- **Root cause:** change detection that trusts a (size, mtime) pair captured at a bad moment.
- **Iridis:** `disk_state()` in `crates/ide-doc/src/io.rs:69` returns `Unchanged` without hashing when the length and mtime are equal. `check_unchanged` (save) uses the same path.
- **Verdict: Immune on ext4** (probe 2: 0/200 same-length external writes right after a save were missed) and **Likely** on 1–2 s timestamps: FAT/exFAT USB drives, HFS+, some SMB, NFS and VM-share mounts. A formatter or codegen that rewrites a file to the same length within one tick is missed, and the next save overwrites it with no conflict prompt.
- **Proposed test:** *unit* (ide-doc): fake a stamp with the same len and mtime but a different hash (write the bytes, then `set_modified` back to the stamped time). Expect `Modified`, which means hashing whenever the mtime is within about 2 s of the stamp or of the save time.
- **Severity:** data loss · **Likelihood:** L. Score 5.

## JB-05: Settings lost (unknown header, truncated file, two writers)
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-39459 · https://youtrack.jetbrains.com/issue/IJPL-8341 · https://youtrack.jetbrains.com/issue/IJPL-225409
- **Symptom:** custom settings silently reset after an update, a crash or an OS shutdown.
- **Root cause:** a config file that is unreadable or "foreign" is treated as empty, and the defaults are then written over it.
- **Iridis:** `crates/ide-ui/src/settings.rs`. `parse()` returns all defaults when the first line is not exactly `iridis-settings 1` (line 343). `load()` maps a read error to the defaults. `update()` re-reads, applies one change and writes, so a newer or older build's file, or a zero-length file after a power cut, loses every other setting on the first toggle. `write_atomic` (line 522) does not fsync, and uses a fixed temp name `settings.txt.tmp`. The writer mutex is per-process only. Contrast `crates/ide-mix/src/trust/tests.rs::corrupt_and_newer_files_are_never_overwritten`, which already guards the trust store.
- **Verdict: Exposed** (code).
- **Proposed test:** *unit* (ide-ui settings): (a) a file headed `iridis-settings 2` plus `update(|s| s.format_on_save = true)` keeps the original file, or a `.bak` copy of it, and refuses to write; (b) an empty file is handled the same way; (c) two threads with separate `Settings::update` calls through two data-dir handles (simulating two processes) lose neither change; (d) the temp file is fsynced before the rename.
- **Severity:** data loss (settings) · **Likelihood:** L–M (alpha testers switch builds). Score 5.

## JB-06: Deleting in the file tree is permanent
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-251529 · https://youtrack.jetbrains.com/issue/IJPL-244485
- **Symptom:** a delete, by the user or by the IDE, removes untracked work. In JetBrains, Local History is the safety net.
- **Root cause:** deletes with no recoverable copy.
- **Iridis:** `crates/ide-fs/src/ops.rs` `DeleteRequest::confirm` (line 174) calls `remove_dir_all`. There is a confirmation dialog with counts, but no trash and no local history.
- **Verdict: Exposed** (by design).
- **Proposed test:** *crate integration* (ide-fs, all platforms): delete a folder with 3 untracked files. Expect them in the OS trash (Freedesktop trash spec, NSFileManager `trashItem`, `IFileOperation`) or in an Iridis-held undo area, and Undo restores them. Until then, a GUI journey should assert that the dialog names the untracked files.
- **Severity:** data loss (user-initiated) · **Likelihood:** L. Score 5.

## JB-07: Long lines and minified files hang the editor, search preview or diff
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-37504 · https://youtrack.jetbrains.com/issue/IJPL-75821 · https://youtrack.jetbrains.com/issue/IJPL-147799
- **Symptom:** opening a file with very long lines, or diffing it, freezes the IDE or garbles the view. Output with lines over 100k characters changes the wrapping behaviour.
- **Root cause:** per-line layout and shaping, or diff work, that is linear or worse in line length and runs on the UI thread.
- **Iridis:** the editor (gpui-kit text layout), `crates/ide-ui/src/editor/syntax.rs` (large-file mode keys on line *count*), the search preview (`crates/ide-search`), the diff view `crates/ide-ui/src/diff_view.rs`, and readable output `crates/ide-output`. Phoenix projects ship `priv/static/assets/*.js`, and minified vendor files are one search hit away.
- **Verdict: Unknown.** No long-line scenario in `perf/e2e.toml` or `perf/bench.toml`.
- **Proposed test:** *perf* (Linux, macOS): open a 2 MB single-line JS file and a 50k-line file with one 500k-character line. Measure first paint, key-to-paint while typing at the end of the long line, scrolling, a Find in Files hit preview on that line, and a git diff of a one-character change. Budget: no frame over 50 ms, and the UI thread never blocked over 100 ms.
- **Severity:** hang · **Likelihood:** L–M. Score 4.5.

## JB-08: Saving through a symlink replaces the link with a regular file
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-2322 · https://youtrack.jetbrains.com/issue/IJPL-86085 · https://youtrack.jetbrains.com/issue/IJPL-3153
- **Symptom:** a file reached through a symlink behaves as a separate file: separate buffers, cache conflicts, changes not seen.
- **Root cause:** symlinks are not resolved consistently, and the "safe write" rename replaces the link.
- **Iridis:** `crates/ide-doc/src/io.rs:369` `fs::rename(tmp, path)`, where `path` is the tree path (`crates/ide-fs/src/walk.rs` lists symlinked files under their link path). The same applies to every helper listed in JB-01.
- **Verdict: Exposed, reproduced.** Probe 1: `link.ex -> real.ex`, open `link.ex`, edit, save. The link became a regular file holding the edit, and `real.ex` was unchanged. git shows a typechange, and other users of the target never see the edit.
- **Proposed test:** *unit* (ide-doc, Unix; Windows with developer-mode symlinks): save through a link. Expect it to stay a link and the target to hold the new bytes (resolve with `canonicalize` before choosing the temp directory). The same for Replace in Files and the Hex `mix.exs` edit. *GUI journey*: a project with a symlinked `config/dev.exs`.
- **Severity:** wrong result (silent and destructive to the repository) · **Likelihood:** L–M. Score 3, listed here for its destructiveness.

## JB-09: Option/AltGr-composed characters can't be typed in the terminal or in Vim mode
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-104809 · https://youtrack.jetbrains.com/issue/IJPL-120191 · https://github.com/KronicDeth/intellij-elixir/issues/2713
- **Symptom:** on German, Nordic or Czech layouts, characters that need Option (macOS) or AltGr (Windows/Linux) are taken as shortcuts or sent as escape sequences. Users can't type `@ [ ] { } | ~ \` in the terminal or IEx.
- **Root cause:** the modifier is treated as Meta even when the layout used it to compose a character.
- **Iridis:**
  - *Terminal:* `crates/ide-term/src/keys.rs::encode_key` (lines 22–120) always prefixes ESC when `alt` is set and sends `key_char`. On macOS, GPUI (`gpui-fast-macos-0.1.23/src/events.rs` ~L463–474) sets `key_char` to the Option-composed character with `alt = true`. German Mac `@` (Option-L) becomes `ESC @`, and Nordic `[` (Option-8) becomes `ESC [`, the start of a CSI sequence. Even on US layouts, Meta users get `ESC ∫` rather than `ESC b`. On Windows, AltGr arrives as Ctrl+Alt and takes the Ctrl branch (`ESC ^Q` for German `@`).
  - *Vim:* `crates/ide-ui/src/vim/keys.rs::from_gpui` (lines 144–151) uses `key`, not `key_char`, whenever alt is held, so `{`, `}`, `[`, `]`, `@`, `|` and `~` become `<M-8>` and so on in normal mode.
  - Bindings such as `shift-alt-f` (`crates/ide-ui/src/actions.rs:311`) also take composed characters.
- **Verdict: Exposed** (code). The tests only cover `alt-b` → `ESC b` (`keys.rs:328`) and ASCII from Vim.
- **Proposed tests:**
  - *unit* (ide-term): `encode_key("l", Some("@"), alt)` sends `@` when an "Option as Meta" setting is off (the default for non-US layouts, as in other terminals), and `ESC l` when it is on. A Windows AltGr case: `ctrl+alt` with `key_char = "@"` sends `@`.
  - *unit* (vim keys): `from_gpui("8", Some("{"), alt)` gives `{`.
  - *GUI journey* (macOS, with a German layout set through `TISSelectInputSource` in the harness): type `%{a: [1|2]}` in the terminal and in Vim insert and normal mode.
- **Severity:** wrong result (blocking for those testers) · **Likelihood:** M (any European Mac tester). Score 4.

## IEX-01: asdf's per-version Mix home is not applied, so Hex is "missing" in the IDE
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/1507 · https://github.com/KronicDeth/intellij-elixir/issues/823 · https://github.com/KronicDeth/intellij-elixir/issues/1760
- **Symptom:** in a terminal `mix test` works. From the IDE, Mix asks "Shall I install Hex?" or says it can't find Hex.
- **Root cause:** the IDE runs the resolved `erl`/`elixir` directly, skipping the version manager's environment (asdf-elixir's exec-env gives each Elixir version its own archives location).
- **Iridis:** `crates/ide-mix/src/toolchain.rs::run_asdf` (line 1235) only runs `asdf which elixir|erl` and uses the bin directories. Environment capture exists for mise (`mise env --json`) but not for asdf.
- **Verdict: Likely.** Confirm asdf-elixir's current `bin/exec-env` (`MIX_ARCHIVES`/`MIX_HOME`) before fixing. Mix's prompt cannot hang, because jobs get null stdin (`crates/ide-mix/src/run.rs:61`, `crates/ide-exunit/src/runner.rs:234`). It fails instead.
- **Proposed test:** *crate integration* (ide-mix, Unix): a fake asdf install whose elixir plugin has `bin/exec-env` exporting `MIX_ARCHIVES=<install>/.mix/archives`. Expect `Toolchain.env` to contain it (or commands to run through `asdf exec`). Plus a *gated Elixir test*: Hex installed only under the per-version archives, then `mix deps.get` through the IDE job succeeds offline from a local repo.
- **Severity:** wrong result · **Likelihood:** M (asdf is common). Score 4.

## IEX-02: Breakpoints in modules with NIFs or `@on_load`
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/681 · https://github.com/KronicDeth/intellij-elixir/issues/837 · https://github.com/KronicDeth/intellij-elixir/issues/3942
- **Symptom:** under the debugger, NIF-backed calls fail with `:not_loaded`, or `on_load` fails with "Upgrade not supported by this NIF library".
- **Root cause:** reloading a module re-runs its `on_load`, and many NIF libraries refuse to load twice.
- **Iridis:** `helper/src/iridis_dbg_compile.erl` recompiles the module from debug_info and hot-loads it on the first breakpoint, then loads the disk beam back on the last. That is two extra loads, each re-running `-on_load` and `erlang:load_nif/2`. `allowed/2` refuses only OTP, erts and helper modules. There is no `on_load` or `nifs` attribute check.
- **Verdict: Likely.**
- **Proposed test:** *gated Elixir test* (Linux, macOS): a fixture module with `@on_load :load` calling a tiny NIF (built with the fixture's Makefile; if no C compiler, use a module whose `on_load` returns `{:error, :upgrade}` on a second load). Set a breakpoint, call a NIF function, clear the breakpoint. Expect either a clear refusal ("module loads a NIF; breakpoints unavailable") or the NIF still working after both reloads. It must never return `nif_error`.
- **Severity:** crash (of the user's code) · **Likelihood:** L. Score 4.

## JB-10: A branch switch from outside the IDE, end to end
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-3799 · https://youtrack.jetbrains.com/issue/IJPL-128125 · https://youtrack.jetbrains.com/issue/IJPL-232123
- **Symptom:** after `git checkout` in a terminal: stale symbols, blank project-tree rows, freezes during the sync, files not reloaded.
- **Root cause:** a burst of external changes is handled piecemeal and the indexes or views end up inconsistent.
- **Iridis:** `crates/ide-fs/src/watch.rs` (storm handling), `crates/ide-ui/src/editor/mod.rs::on_disk_changes` (line 1779), `crates/ide-index`, `ide-lsp` (`workspace/didChangeWatchedFiles`), and the ide-exunit catalog.
- **Verdict: Covered at unit level** (`crates/ide-fs/tests/watch.rs::storm_of_10k_changes_is_bounded_and_ends_correct`, `::external_change_of_open_documents`). The `git-workflow` journey switches branches, but not with diverging files open.
- **Proposed test:** *GUI journey* (Linux, macOS): fixture with branch B that edits an open clean file, deletes an open file, renames a module and adds 300 files. With one dirty buffer also open, run `git checkout B` in the TERMINAL tab. Expect:
  - the clean tab reloaded and the deleted tab marked;
  - the dirty tab showing the conflict banner, not overwritten;
  - Go to Symbol finding the renamed module, and the old one gone, within 2 s;
  - the test catalog updated;
  - Expert diagnostics updated;
  - no frame over 100 ms.
- **Severity:** wrong result · **Likelihood:** L–M (the path is very common, but unit-covered). Score 3.

## JB-11: Disk changes go unseen where the OS sends no events
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-123028 · https://youtrack.jetbrains.com/issue/IJPL-215940 · https://youtrack.jetbrains.com/issue/IJPL-2176
- **Symptom:** external edits (WSL, network mounts, containers) are never picked up, or the file watcher fails to start.
- **Root cause:** relying on native notifications only, with no resync when the window is activated.
- **Iridis:** `crates/ide-ui/src/workspace.rs:630`: window activation reloads only trust and git. There is no `check_disk` of open documents. A watch-limit error (`crates/ide-fs/src/watch.rs:410`) becomes only a `WorkspaceEvent::Warning` (`crates/ide-fs/src/service.rs:252`).
- **Verdict: Likely.** This applies to Docker Desktop bind mounts, sshfs, SMB, NFS, VirtualBox and Parallels shares, and `/mnt/c` from WSL. The save-time conflict check prevents a silent overwrite, so the result is a stale view, not data loss.
- **Proposed tests:**
  - *crate integration* (ide-ui editor, headless): with the watcher disabled, change an open clean file externally, then fire window activation. Expect a reload, a conflict banner when the file is dirty, and a deleted mark when it is gone.
  - *unit* (ide-fs): with `max_user_watches` exhausted (simulated `MaxFilesWatch`), expect a persistent banner, and a fallback to activation-time restat for the unwatched directories.
- **Severity:** wrong result · **Likelihood:** L–M. Score 3.

## JB-12: Synchronous save-all with fsync on the UI thread
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-39652 · https://youtrack.jetbrains.com/issue/IJPL-158762
- **Symptom:** the IDE sits at "Saving…" for seconds or minutes.
- **Root cause:** blocking I/O on the UI thread.
- **Iridis:** `crates/ide-ui/src/editor/mod.rs::save_all_now` (line 2042, before every test run or Mix job) and `save_all_blocking` (line 2021, on close) call `Document::save()` inline, with a full-file read when the mtime differs plus `sync_all`, for each dirty tab.
- **Verdict: Exposed** (code). Milliseconds on a local SSD. Network home directories, encrypted disks and HDDs can stall it.
- **Proposed test:** *perf* (Linux): 30 dirty 1 MB tabs on a filesystem slowed with `dm-delay`, or with a `fsync` shim (LD_PRELOAD in the harness), then Run Tests. Budget: no UI-thread stall over 100 ms, and the run starts only after every file is durable.
- **Severity:** hang (short) · **Likelihood:** L. Score 3.

## JB-13: One file under two paths gets two buffers
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-2322 · https://youtrack.jetbrains.com/issue/IJPL-3093
- **Symptom:** two buffers for the same file; edits in one don't appear in the other; cache-conflict dialogs.
- **Root cause:** buffers keyed by the path string, not by identity.
- **Iridis:** `DocStore::find` (`crates/ide-doc/src/store.rs:184`) compares paths literally. CLI file arguments are canonicalized (`crates/ide-ui/src/paths.rs:266`), but tree, search and LSP paths are not. So `iridis lib/link.ex` and a click on `lib/link.ex` in the tree open two buffers. macOS NFD/NFC names and case-insensitive volumes add more ways in.
- **Verdict: Exposed** (code).
- **Proposed test:** *unit* (ide-doc store): `open("a/link.ex")` then `open(canonical)` returns the same `DocId` (key by `(dev, inode)` or by canonical path). *GUI journey* (macOS): open `Café.ex` from the tree and from an Expert diagnostic URI in NFC. Expect one tab.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-14: Enter or paste in a CRLF file writes LF
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-29938 · https://youtrack.jetbrains.com/issue/IJPL-47242 · https://youtrack.jetbrains.com/issue/IJPL-57613
- **Symptom:** line endings change unexpectedly, or files end up with mixed endings.
- **Root cause:** new text is not given the file's line terminator.
- **Iridis:** `docs/adr/0124-ide-doc-encoding-line-endings-and-saving.md` line 57 says new lines typed into CRLF files are LF until Enter is mapped. `Document::newline()` is used only by the formatter (`crates/ide-ui/src/editor/format.rs:84`). Replace in Files and refactors insert the replacement text verbatim.
- **Verdict: Exposed** (documented open item).
- **Proposed test:** *GUI journey* (all platforms, matters most on Windows): a CRLF file, press Enter, paste a 3-line LF snippet, Replace All with a replacement containing `\n`, save. Expect only CRLF in the file. Plus an *ide-doc unit test* for `newline()` on a mixed file staying byte-identical.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-15: Saving over a read-only file succeeds silently
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-46832
- **Symptom:** the IDE overwrites files the user made write-protected.
- **Root cause:** writing through a temp file and a rename only needs write access to the directory, not to the file.
- **Iridis:** every `write_atomic` listed in JB-01.
- **Verdict: Exposed, reproduced.** Probe 5: a mode-0444 file was saved without error, and the content changed (the mode stayed 0444).
- **Proposed test:** *unit* (ide-doc): saving a 0444 file returns a `ReadOnly`/permission error that the UI turns into "Make writable and save?". The same for Replace in Files.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-16: A save drops ownership, ACLs, extended attributes and hard links
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-254860
- **Symptom:** ACL-shared files misbehave after a save: misleading dialogs, rights changed.
- **Root cause:** a new inode replaces the old one, keeping the mode bits only.
- **Iridis:** `crates/ide-doc/src/io.rs:365–369` copies only `permissions()`. ACLs, xattrs (macOS tags, quarantine, SELinux labels), ownership in group-shared directories and hard links are lost.
- **Verdict: Likely** (code).
- **Proposed test:** *unit* (Linux): `setfacl -m u:nobody:rw`, an xattr `user.x=1` and a hard link, then save. Expect all three preserved, or a fallback to an in-place write when the file has extra links or ACLs.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-17: Temp files are left behind after a crash
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-251614
- **Symptom:** stray temp files next to sources after a failed save.
- **Root cause:** nothing cleans them up when the process dies between create and rename.
- **Iridis:** `.<name>.iridis-save-<pid>` (ide-doc, ide-fs), `.<name>.iridis-replace.tmp`, `.<name>.iridis-hex.tmp`, `.<name>.iridis-gen-<pid>` and `settings.txt.tmp`. No sweep was found. They show up in `git status`, the tree and searches.
- **Verdict: Likely.**
- **Proposed test:** *crash case* (xtask): SIGKILL during a save of a large file (stall `sync_all` with an fsync shim). After restart, expect no `.iridis-*` files in the project, or each one listed and removed once its pid is dead.
- **Severity:** annoyance · **Likelihood:** L. Score 1.

## JB-18: A stale `.git/index.lock` after a killed git
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-101848 · https://youtrack.jetbrains.com/issue/IJPL-101840 · https://youtrack.jetbrains.com/issue/IJPL-196108
- **Symptom:** after a cancelled or crashed git operation, every later one fails with "index.lock: File exists".
- **Root cause:** git's lock survives a SIGKILL.
- **Iridis:** `crates/ide-git/src/cli.rs`: cancel and timeout stop the tree (SIGTERM, then SIGKILL after the grace period). Nothing detects a stale lock. `xtask/src/journeys/crash.rs:724` only *notes* whether the lock exists after `mid_commit`.
- **Verdict: Likely.**
- **Proposed test:** *crate integration* (ide-git): create `.git/index.lock` older than 1 minute with no git process running, then stage. Expect `ErrorKind::IndexLocked` with a "Remove stale lock" offer that never removes a lock while a git process for that repo is alive. Make the crash case assert that state.
- **Severity:** annoyance · **Likelihood:** L. Score 1.

## JB-19: Symlinked directories in the project are invisible
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-3153 · https://youtrack.jetbrains.com/issue/IJPL-4491
- **Symptom:** files under symlinked folders are not seen or refreshed.
- **Root cause:** symlinked directories are listed but not followed.
- **Iridis:** `crates/ide-fs/src/walk.rs:455`. So monorepos with `apps/shared -> ../../shared` lose the tree, search, index and watching for that app.
- **Verdict: Exposed** (by design: no loops, no double counting).
- **Proposed test:** *crate integration* (ide-fs plus ide-index): an umbrella whose `apps/b` is a symlink to a directory outside the root. Expect the app visible as a linked root (followed once, loop-safe, watched), or a visible "linked folder not indexed" row.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-03: Stepping into the Elixir stdlib while watches or evaluation use the same modules
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/1167 · https://github.com/KronicDeth/intellij-elixir/issues/1340
- **Symptom:** the debugger stops in unexpected places (for example in `Process.send_after`) or hangs.
- **Root cause:** breakpoints or instrumentation in shared library code are hit by unrelated processes, including the debugger's own helpers.
- **Iridis:** `helper/src/iridis_dbg_compile.erl::allowed/2` refuses OTP modules only. Elixir's stdlib (`Enum`, `String`, `Kernel`) can be instrumented. `iridis_dbg_eval` runs Elixir evaluation in its own spawned process, which is not the agent, so a breakpoint in `Enum.map/2` could pause a watch until its deadline.
- **Verdict: Unknown.**
- **Proposed test:** *gated Elixir test* (Linux): a breakpoint in `Enum.map/2` (open from the toolchain sources) plus a watch `Enum.count(list)`. Expect the watch to evaluate without pausing (exempt evaluation processes), and the app's own `Enum.map` to stop as normal.
- **Severity:** hang (bounded) · **Likelihood:** L. Score 3.

## IEX-04: Removed dependencies linger in the index
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/5084 · https://github.com/KronicDeth/intellij-elixir/issues/3986
- **Symptom:** completion and navigation still offer a dependency removed from `mix.exs`. Transitive dependencies are missing.
- **Root cause:** library lists derived from the wrong source, or not pruned.
- **Iridis:** `crates/ide-index/src/depcache` (keys from `mix.lock`, ADR 0261). Mix keeps unlocked entries in `mix.lock` until `deps.unlock --unused`.
- **Verdict: Unknown.**
- **Proposed test:** *crate integration* (ide-index): remove `{:jason, …}` from `mix.exs` but keep `mix.lock` and `deps/jason`. Expect `Jason` gone from completion after the re-probe (follow `mix deps` output or the `mix.exs` deps, not `mix.lock` alone). Transitive deps from `mix.lock` stay.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-05: Large `~H` heredocs and HEEx files highlight in quadratic time
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/4547 · https://github.com/KronicDeth/intellij-elixir/issues/5174 · https://github.com/KronicDeth/intellij-elixir/issues/5189
- **Symptom:** highlighting slows with the square of the heredoc's length. Typing `class={` or Enter between tags misbehaves.
- **Root cause:** one injection range per heredoc line, re-walked on every access; auto-pairing that doesn't know HEEx.
- **Iridis:** `crates/ide-index/src/framework/heex.rs`, `tree-sitter-heex`, and the editor's injection highlighting.
- **Verdict: Unknown.**
- **Proposed tests:**
  - *perf*: a 2,000-line `~H"""` heredoc and a 2,000-line `.heex` file. Budget: keystroke to highlight under 16 ms at the end of the file.
  - *GUI journey*: typing `class={` inside `~H` leaves `class={}`, and Enter between `<div>` and `</div>` indents.
- **Severity:** hang · **Likelihood:** L. Score 3.

## IEX-06: Project paths with spaces, Unicode or quotes
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/603 · https://github.com/KronicDeth/intellij-elixir/issues/192 · https://github.com/KronicDeth/intellij-elixir/issues/1596
- **Symptom:** commands break on quoted paths (`\Elixir\bin\mix was unexpected`), `UnicodeConversionError`, file access errors.
- **Root cause:** quoting of paths passed to the VM.
- **Iridis:** `crates/ide-exunit/src/formatter.rs:380–407` (ERL_AFLAGS quoting, `Unquotable`) and `crates/ide-runtime/src/helper/launch.rs` (quoting comment).
- **Verdict: Covered at unit level.** No gated run starts from such a path: `crates/ide-exunit/tests/elixir.rs::copy_fixture` uses `CARGO_TARGET_TMPDIR/exunit-<tag>-<pid>`.
- **Proposed test:** *gated Elixir test* (Linux, macOS, Windows): copy `fixtures/library` to `…/My Proj (é) 'x'/sample bank` with a cache root containing a space. Run ExUnit, the runtime helper, a debug stop and `mix format`. Expect the same results as the plain path.
- **Severity:** wrong result · **Likelihood:** L (macOS folder names often have spaces). Score 2.

## IEX-07: Pathological source in the lexer and parser
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/361 · https://github.com/KronicDeth/intellij-elixir/issues/1562 · https://github.com/KronicDeth/intellij-elixir/issues/470
- **Symptom:** an unclosed string freezes the editor for tens of seconds. `:"a#{b}"` atoms, `with` clauses or deep nesting cause hangs or StackOverflowErrors. Multi-letter sigils and `name@en:` keys mis-lex (https://github.com/KronicDeth/intellij-elixir/issues/3542, https://github.com/KronicDeth/intellij-elixir/issues/1211).
- **Root cause:** recursive analysis and full-file re-lexing after a token-changing edit.
- **Iridis:** tree-sitter-elixir plus the hand scanner (`crates/ide-index/src/scan/lex.rs`).
- **Verdict: Covered** for lexing: `fixtures/parse/{sigils,heredocs,interpolation,incomplete_mid_edit}.ex` (including `~SQL` and `:"quoted #{x} atom"`), `crates/ide-index/tests/golden.rs`, and the `scan_props.rs` fuzz alphabet with `@ ? :`. **Gap:** no timing for an unclosed `"""` at the top of a large file, and no depth test for the extractor's recursion.
- **Proposed tests:**
  - *perf*: insert `"""` at line 1 of a 10k-line file and type 20 characters. Budget: re-highlight p95 under 16 ms.
  - *unit*: a 5,000-deep nested list or tuple, and 2,000 chained `|>`. Expect index extraction to finish without stack overflow (run in a 256 KB-stack thread).
- **Severity:** hang / crash · **Likelihood:** L. Score 3–4.

## JB-20: HiDPI, fractional scaling, Wayland and input methods (IBus, Fcitx, dead keys)
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-146619 · https://youtrack.jetbrains.com/issue/IJPL-122454 · https://youtrack.jetbrains.com/issue/IJPL-119711
- **Symptom:** blurry fonts at fractional scales, keyboard input blocked by IBus, AltGr characters impossible.
- **Root cause:** the platform layer: the toolkit's DPI and IME integration.
- **Iridis:** the gpui-fast-linux and macOS platform crates; `crates/ide-ui/src/window_fit.rs`.
- **Verdict: Unknown.** It belongs to the platform layer, but the alpha will meet it.
- **Proposed test:** *GUI journey, manual-assisted* (Ubuntu GNOME Wayland at 125% and 150%; X11 with IBus and Fcitx5): dead-key `´ e` → `é`, compose, a CJK IME preedit, then a screenshot diff of 13 px text at 125%. Linux only.
- **Severity:** wrong result · **Likelihood:** L–M on Linux. Score 3.

## JB-21: Undo across an external reload
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-168140 · https://youtrack.jetbrains.com/issue/IJPL-31069
- **Symptom:** undo errors out, or is refused, after a file changed externally right after a save (a formatter hook).
- **Root cause:** undo history that is invalidated, or mismatched, after a disk reload.
- **Iridis:** `Document::reload` and `reload_from_view` (`crates/ide-doc/src/document.rs:702`): the reload is one undoable change, and the view owns history (ADR 0121).
- **Verdict: Unknown**, likely fine.
- **Proposed test:** *crate integration* (ide-ui editor, headless): edit, save, an external tool rewrites the file, silent reload, Undo. Expect the pre-reload text back, the tab dirty, and the next save asking nothing. A second Undo continues into the user's own edits.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-08: Test names with special characters in reruns
- **Sources:** https://youtrack.jetbrains.com/issue/IDEA-198845 · https://youtrack.jetbrains.com/issue/IDEA-156780 · https://github.com/KronicDeth/intellij-elixir/issues/1912
- **Symptom:** a test whose name has unusual characters can't be navigated to or rerun; reruns pick the wrong tests; line-filtered runs from the IDE fail.
- **Root cause:** test identity passed through CLI filters and shell quoting.
- **Iridis:** `crates/ide-exunit/src/rerun.rs` (`--only "test:<name>"` for tests generated on a shared line).
- **Verdict: Immune on Unix, by probe.** `mix test … --only "test:<name>"` ran exactly the intended test for `a: b`, `quotes "x"`, a trailing space, an embedded newline, `é ✓`, leading spaces and `describe "outer: d"`. **Unknown on Windows** (`mix.bat` argument quoting).
- **Proposed test:** *gated Elixir test* (Windows, then all): the 7 names above in a comprehension-generated test file, then `rerun_test`. Expect exactly one test run each time.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-09: An umbrella whose root and app share a name, and `mix.exs` option shapes
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/3812 · https://github.com/KronicDeth/intellij-elixir/issues/4716 · https://github.com/KronicDeth/intellij-elixir/issues/2778
- **Symptom:** import fails ("module already exists"); the wrong dep path is chosen when options come in a different order.
- **Root cause:** static reading of `mix.exs` that differs from Mix.
- **Iridis:** `crates/ide-mix/src/project/{files.rs,probe.rs}` (provisional static read, then a trusted probe).
- **Verdict: Covered** for the probe path (umbrella fixture tests in `crates/ide-exunit/tests/elixir.rs::umbrella_fixture_failures_reruns_and_seed`, `::umbrella_app_directory_run_keeps_project_formatters`). Same-name root and app is not covered.
- **Proposed test:** *gated Elixir test*: an umbrella `emqx/` with `apps/emqx`, plus `{:foo, in_umbrella: true, path: "vendor/foo"}`. Expect two distinct apps in the catalog, Go to File and runs from both, and the dep resolved to `vendor/foo`.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-10: Toolchain detection variants
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/3141 · https://github.com/KronicDeth/intellij-elixir/issues/912 · https://github.com/KronicDeth/intellij-elixir/issues/1389
- **Symptom:** "SDK may be corrupt" or "cannot detect version" for asdf, Homebrew (Apple Silicon `/opt/homebrew`, `HEAD-<sha>` versions), Chocolatey, Gentoo or WSL installs.
- **Root cause:** path heuristics and version-string parsing.
- **Iridis:** `crates/ide-mix/src/{toolchain.rs,manager.rs,version.rs,launch_env.rs}` and `crates/ide-toolchain`.
- **Verdict: Covered** for asdf, mise, shims, the Homebrew and MacPorts PATH fixups (ADR 0370) and rc/dev versions (`version.rs` tests). Not covered: kerl `activate` without a manager, Nix profiles, vfox (https://github.com/KronicDeth/intellij-elixir/issues/3798), and a source-built Elixir reporting `1.21.0-dev (abc123)`.
- **Proposed test:** *unit* (ide-mix toolchain with fake installs): a kerl install activated only in `.zshrc` (found through the login shell), `~/.nix-profile/bin`, a vfox shim, and the `elixir --version` text of a source build. Expect a resolved toolchain or a precise Problem for each.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-11: IEx run consoles (arguments, clearing, ANSI, environment)
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/1375 · https://github.com/KronicDeth/intellij-elixir/issues/1692 · https://github.com/KronicDeth/intellij-elixir/issues/5105
- **Symptom:** IEx arguments dropped, ANSI shown as text on Windows, the whole environment (secrets included) printed into the console.
- **Root cause:** IEx run inside a console that is not a terminal, with ad-hoc argument handling.
- **Iridis:** `crates/ide-mix/src/run_config.rs` and `crates/ide-term` (IEx runs in a real PTY).
- **Verdict: Covered** for PTY behaviour and the environment (`crates/ide-term/tests/g4.rs::run_config_iex_session_env_links_and_clean_stop`; audit logs record env *names* only, `crates/ide-proc/tests/unix.rs::audit_records_argv_cwd_and_env_names_only`; readable-output redaction journey). Unknown for IEx arguments.
- **Proposed test:** *gated Elixir test*: a run config `iex --dot-iex .iexa.exs -S mix` with a secret env var. Expect `.iexa.exs` loaded, the secret value never in the scrollback, and Clear working.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-22: Environment values in run configurations
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-11613 · https://youtrack.jetbrains.com/issue/IJPL-200754 · https://youtrack.jetbrains.com/issue/IJPL-16544
- **Symptom:** values with newlines, `;` or `=` are split or mangled.
- **Root cause:** a list encoding that collides with value characters.
- **Iridis:** `crates/ide-mix/src/run_config.rs` (TOML-like file with escaping near line 656; secrets never stored).
- **Verdict: Unknown**, probably fine.
- **Proposed test:** *unit*: round-trip values `a=b`, `x;y;z`, `line1\nline2` and a `"`-quoted JSON blob through save and load, then spawn `printenv` through `apply`. Expect the bytes identical.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-23: Commit with hooks, GPG signing and case-only renames
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-112969 · https://youtrack.jetbrains.com/issue/IJPL-86596 · https://youtrack.jetbrains.com/issue/IJPL-104005
- **Symptom:** a pre-commit hook's `git add` is ignored, signing fails for lack of a TTY, a case-only rename fails with a pathspec error.
- **Root cause:** committing with explicit pathspecs or plumbing, and assuming a TTY.
- **Iridis:** `crates/ide-git/src/commit.rs` (`git commit -F -` on the index, no pathspec), `cli.rs` (`GIT_TERMINAL_PROMPT=0`, `GPG_TTY` removed, timeout).
- **Verdict: Covered** (`crates/ide-git/tests/writes.rs::signing_failures_and_hangs_are_reported`, `::untrusted_commits_run_no_hooks_and_no_repository_programs`, `::amend_replaces_the_last_commit`).
- **Proposed tests:** *crate integration* additions: (a) a pre-commit hook that `git add`s a generated file. Expect it in the commit. (b) With `core.ignorecase=true`, rename `Foo.ex` → `foo.ex` through `ide_fs::ops::rename`, stage all and commit. Expect the rename in the commit.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-24: Line endings renormalised when staging
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-105146 · https://youtrack.jetbrains.com/issue/IJPL-208047 · https://youtrack.jetbrains.com/issue/IJPL-101106
- **Symptom:** committing one line rewrites every line ending; shelve or unshelve converts CRLF.
- **Root cause:** `git add` flags or patch round-trips that apply eol conversion to the whole file.
- **Iridis:** `crates/ide-git/src/write.rs` (blobs written with git's clean conversion, `--path=`).
- **Verdict: Covered** (`writes.rs::crlf_bom_and_new_files_stage_by_line`).
- **Proposed test:** *crate integration*: a matrix of `core.autocrlf` {false, true, input} × `.gitattributes` {none, `* text=auto`, `*.ex eol=crlf`} × file {LF, CRLF}. Stage one hunk. Expect `git diff --cached --stat` to show one line changed in every cell.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-25: Submodules, worktrees and separate git directories
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-76208 · https://youtrack.jetbrains.com/issue/IJPL-238060 · https://youtrack.jetbrains.com/issue/IJPL-242705
- **Symptom:** a submodule pointer change isn't shown; the git root isn't found inside a worktree kept in a hidden folder; a submodule is mistaken for a worktree.
- **Root cause:** finding repositories by a `.git` *directory*.
- **Iridis:** `crates/ide-git/src/repo.rs` (follows `gitdir:` files; `RepoKind`).
- **Verdict: Covered** (`crates/ide-git/tests/discovery.rs::kinds_of_repositories`: linked worktree, submodule, separate git dir, bare).
- **Proposed test:** *crate integration* addition: a worktree under `.worktrees/b` opened at a subdirectory; a submodule whose own file is edited. Expect the parent's status to list the submodule as modified after the service refresh.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-26: Credential prompts for fetch, pull and push
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-98089 · https://youtrack.jetbrains.com/issue/IJPL-37161
- **Symptom:** authentication fails or the IDE keeps asking for passwords.
- **Root cause:** git run without a terminal, through custom askpass handling.
- **Iridis:** `crates/ide-git/src/cli.rs` (network commands run as terminal argv).
- **Verdict: Immune.** fetch, pull and push run in the TERMINAL, where the user's helpers, ssh-agent and prompts work.
- **Proposed test:** none beyond the existing local bare-remote push in the `git-workflow` journey.
- **Severity:** annoyance · **Likelihood:** L. Score 1.

## JB-27: Orphaned processes
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-108783 · https://youtrack.jetbrains.com/issue/IJPL-159752 · https://youtrack.jetbrains.com/issue/IDEA-381405
- **Symptom:** dev servers keep running after the terminal or IDE closes; stopping a debuggee paused at a breakpoint leaves workers behind.
- **Root cause:** killing the direct child only, and paused processes ignoring signals.
- **Iridis:** `crates/ide-proc` (process groups and sessions, a watchdog, Job Objects; `epmd` spared).
- **Verdict: Covered** (`crates/ide-proc/tests/unix.rs::ide_crash_leaves_no_owned_process`, `::pty_shell_with_job_control_is_fully_stopped`, `::setsid_child_is_owned_and_stopped`; `tests/elixir.rs::phoenix_server_with_watchers_leaves_no_owned_processes`; `crates/ide-debug/tests/test_run_elixir.rs::cancel_while_paused_ends_the_run_and_the_vm`).
- **Proposed test:** *GUI journey* addition: close a TERMINAL tab running `mix phx.server` (PTY, job control), and quit the IDE with a paused debug session. Expect no owned pids after 7 s (grace 5 s, kill 2 s).
- **Severity:** annoyance · **Likelihood:** L. Score 1.

## JB-28: macOS GUI launch environment and noisy login shells
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-46963 · https://youtrack.jetbrains.com/issue/IJPL-104724 · https://youtrack.jetbrains.com/issue/IJPL-213980
- **Symptom:** PATH missing entries when launched from Finder; iTerm shell integration corrupts the captured environment; a bad `LC_CTYPE` in the terminal.
- **Root cause:** reading the shell environment from noisy output.
- **Iridis:** `crates/ide-mix/src/launch_env.rs` (ADR 0370) and `toolchain.rs::login_shell` (lines 1418–1530, `__IRIDIS_PATH__` markers, 10 s bound).
- **Verdict: Covered** (`crates/ide-mix/src/toolchain/tests.rs`). Gap: shells outside the allow-list (nu, xonsh, elvish) only get an Info.
- **Proposed test:** *unit*: a fake zsh whose rc prints iTerm OSC 1337 sequences, a motd and an `echo` of a fake marker before the real one. Expect the PATH parsed exactly. A fish config that sets PATH as a list. Expect `:` joins.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-29: Rerun failed and the test tree falling out of sync
- **Sources:** https://youtrack.jetbrains.com/issue/IDEA-55850 · https://youtrack.jetbrains.com/issue/IDEA-233306
- **Symptom:** "Rerun failed" reruns everything or nothing.
- **Root cause:** rerun state taken from a manifest that other runs overwrite.
- **Iridis:** `crates/ide-exunit/src/rerun.rs` (explicit locations, `MAX_EXPLICIT_LOCATIONS`) and `catalog.rs`.
- **Verdict: Covered** (`rerun.rs::rerun_failed_uses_locations_and_says_when_siblings_run`, `crates/ide-exunit/tests/phase_d.rs::catalog_reconciles_real_runs`, `::targets_select_exactly_their_tests`).
- **Proposed test:** none.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-30: Output interleaving and attribution under async tests
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-147530
- **Symptom:** stdout and stderr lines out of order; output shown against the wrong test.
- **Root cause:** two pipes merged after the fact.
- **Iridis:** `crates/ide-exunit/src/model.rs::ConsoleSpan` (`alone` flag, documented approximation).
- **Verdict: Covered** by design.
- **Proposed test:** *GUI journey*: in an `async: true` module, two tests each print 50 lines. Expect each test's output panel marked "may include other tests' output", with no flag on a sync module.
- **Severity:** annoyance · **Likelihood:** L. Score 1.

## JB-31: ANSI progress, carriage returns and stdin in run output
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-60198 · https://youtrack.jetbrains.com/issue/IJPL-147796
- **Symptom:** progress bars that use cursor-up render wrong; console `readLine` skips input.
- **Root cause:** a console that is not a terminal emulator.
- **Iridis:** `crates/ide-output/src/clean.rs` (CR and ANSI handling), and IEx and terminal runs on alacritty_terminal.
- **Verdict: Covered** (`crates/ide-output` clean tests; `crates/ide-term/tests/conformance.rs::iex_prompt_redraw_and_colours`, `::scrolled_view_stays_put_while_output_arrives`, `::resize_reflows_the_primary_screen`).
- **Proposed test:** none.
- **Severity:** annoyance · **Likelihood:** L. Score 1.

## JB-32: Workspace trust inconsistencies
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-253698 · https://youtrack.jetbrains.com/issue/IJPL-21143 · https://youtrack.jetbrains.com/issue/IJPL-249106
- **Symptom:** a project reports trusted while in Safe Mode; trusting a parent folder doesn't apply; granting trust doesn't reload.
- **Root cause:** trust state cached in several places.
- **Iridis:** `crates/ide-mix/src/trust` and `crates/ide-ui/src/trust.rs`; activation reload at `crates/ide-ui/src/workspace.rs:630`.
- **Verdict: Covered** (`crates/ide-mix/src/trust/tests.rs::nested_roots_inherit_downward_only`, `::symlinks_resolve_to_the_target`, `::second_process_changes_are_merged`; `crates/ide-debug/tests/values.rs::trust_granted_while_attached_turns_evaluation_on`; the C-01 audit).
- **Proposed test:** *GUI journey* addition: trust the parent folder in window 2 while window 1 shows Restricted Mode. Expect window 1 to drop the banner on activation and start Expert without a restart.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-33: Index and cache corruption, or a full reindex at every start
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-2937 · https://youtrack.jetbrains.com/issue/IJPL-2165 · https://youtrack.jetbrains.com/issue/IJPL-3021
- **Symptom:** a full reindex after every OS shutdown; "storage corrupted" exceptions; projects that won't reopen after a VFS corruption (https://youtrack.jetbrains.com/issue/IJPL-2343).
- **Root cause:** dirty flags that survive an unclean exit, and caches trusted without a check.
- **Iridis:** `crates/ide-index/src/depcache` (checksummed entries, unique temp names) and `crates/ide-fs/src/snapshot.rs` (warm open).
- **Verdict: Covered** (`crates/ide-index/tests/depcache.rs::corrupt_or_partial_entries_are_discarded_and_rewritten`, `crates/ide-fs/tests/warm_open.rs::damaged_or_foreign_files_are_not_trusted`, the crash cases in `xtask/src/journeys/crash.rs`).
- **Proposed test:** *crash case* addition: SIGKILL during the first cold index of `big_project`, then restart. Expect a warm or partial reuse with no "index corrupted" log, and time-to-work within the warm budget plus the missing work.
- **Severity:** hang · **Likelihood:** L. Score 3.

## JB-34: Find and Replace in Files correctness
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-49906 · https://youtrack.jetbrains.com/issue/IJPL-6917 · https://youtrack.jetbrains.com/issue/IJPL-49220
- **Symptom:** results change after toggling case sensitivity; broken caches; long-line hits truncated.
- **Root cause:** stale search caches and excerpt handling.
- **Iridis:** `crates/ide-search/src/project` (dirty-buffer overlays, binary skip, cap, conflict checks).
- **Verdict: Covered** (`crates/ide-search/tests/search.rs` including `cap_truncates_exactly_and_says_so`). Long-line excerpts are under JB-07; writes are under JB-01, JB-08 and JB-15.
- **Proposed test:** none beyond those.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## JB-35: Encodings, BOMs and undo of UTF-8 text
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-48410 · https://youtrack.jetbrains.com/issue/IJPL-52310
- **Symptom:** undo after save corrupts UTF-8; encoding guessed wrong.
- **Root cause:** decode and encode round-trips.
- **Iridis:** `crates/ide-doc/src/io.rs` (verbatim UTF-8, BOM flag, lossy decode opens read-only).
- **Verdict: Covered** (`crates/ide-doc/tests/files.rs::round_trip_is_byte_identical`, `::non_utf8_opens_read_only_and_is_never_written`, `::encoding_and_line_ending_detection`).
- **Proposed test:** none.
- **Severity:** data loss · **Likelihood:** L (covered). Score 5, listed with the covered classes.

## JB-36: LSP positions, URIs and server restarts
- **Sources:** https://youtrack.jetbrains.com/issue/IJPL-214836 · https://youtrack.jetbrains.com/issue/IJPL-28967
- **Symptom:** diagnostics are not refreshed after edits or quick fixes.
- **Root cause:** stale server state.
- **Iridis:** `crates/ide-lsp/src/{pos.rs,uri.rs,session.rs}` (negotiated encoding, vscode-uri-compatible encoding, capped backoff restarts, `didChangeWatchedFiles`).
- **Verdict: Covered** (`pos.rs::utf16_columns`, `uri.rs::unix_round_trip` with space, `é`, `#`, `?`; `crates/ide-lsp/tests/expert.rs`). Gap: NFC/NFD names on macOS (see JB-13).
- **Proposed test:** see JB-13.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-12: Debugger connection (cookies, epmd, BIG_CREATION, timeouts)
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/1805 · https://github.com/KronicDeth/intellij-elixir/issues/3362 · https://github.com/KronicDeth/intellij-elixir/issues/721
- **Symptom:** "rejected since it cannot handle BIG_CREATION / V4_NC", `:ehostunreach`, `:etimedout`, or stuck at "Waiting for debugger to attach" (https://github.com/KronicDeth/intellij-elixir/issues/3084).
- **Root cause:** a JVM-side Erlang distribution node (JInterface) with old distribution flags and network-dependent node names.
- **Iridis:** `crates/ide-runtime/src/channel` (loopback TCP with a one-time token; no distribution).
- **Verdict: Immune.** No distribution, cookie or epmd involvement. `crates/ide-debug/tests/session.rs::another_debugger_holding_the_slot_is_reported` and `::a_vm_without_the_debugger_is_unavailable…` cover the remaining failure paths.
- **Proposed test:** none. Optional: run the debug test on a host whose `localhost` resolves to `::1` only. Expect the channel to bind and connect on 127.0.0.1 explicitly.
- **Severity:** crash · **Likelihood:** L. Score 4.

## IEX-13: The debugger interprets everything (ssl, mox, Logger, ETS limits)
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/677 · https://github.com/KronicDeth/intellij-elixir/issues/1602 · https://github.com/KronicDeth/intellij-elixir/issues/1049
- **Symptom:** "Too many db tables", HTTPS pages fail in debug mode, mocks raise.
- **Root cause:** `:int` interpreting every module on the code path.
- **Iridis:** `helper/src/iridis_dbg_compile.erl` (on-demand, per-module instrumentation).
- **Verdict: Immune** (`crates/ide-debug/tests/lines_elixir.rs::phoenix_tests_pass_with_every_module_instrumented`; `docs/adr` 0492, 0523).
- **Proposed test:** none.
- **Severity:** crash · **Likelihood:** L. Score 4.

## IEX-14: A breakpoint still hits after removal; reloads; stale beams
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/1864 · https://github.com/KronicDeth/intellij-elixir/issues/1867 · https://github.com/KronicDeth/intellij-elixir/issues/1062
- **Symptom:** a removed breakpoint keeps pausing; live reload breaks debugging; "Invalid beam file".
- **Root cause:** IDE and VM breakpoint state out of sync; source and beam mismatch.
- **Iridis:** `crates/ide-debug` and `helper/src/iridis_dbg*.erl` (the MD5 rule).
- **Verdict: Covered** (`crates/ide-debug/tests/session.rs::clearing_a_breakpoint_in_flight_clears_it_in_the_engine`, `::breakpoints_follow_line_edits_and_are_rearmed_on_save`, `::source_check_uses_the_vms_compiled_path`; `running_app_elixir.rs::attach_to_the_running_app_and_keep_breakpoints_across_reloads`).
- **Proposed test:** none.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-15: The test-runner formatter breaks on new ExUnit events or exotic diffs
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/2083 · https://github.com/KronicDeth/intellij-elixir/issues/1759 · https://github.com/KronicDeth/intellij-elixir/issues/1674
- **Symptom:** "does not know how to process event `suite_finished`"; the runner crashes on `ExUnit.Diff` output or invalid iolists, and no results are shown.
- **Root cause:** a formatter that pattern-matches exact event shapes and renders diffs itself.
- **Iridis:** `formatter/lib` (protocol 1, ETF payloads, ADRs 0090–0094) and `crates/ide-exunit/src/event.rs` (unknown keys tolerated).
- **Verdict: Covered** across the toolchain cells (`crates/ide-exunit/tests/elixir.rs::library_fixture_events_and_seed` and others).
- **Proposed test:** *gated Elixir test* addition: failures comparing nested maps with structs, a 1 MB binary, improper lists, a `%Plug.Conn{}`-like struct, and an assertion inside `Task.async`. Expect each failure rendered, the run completed, and no formatter crash in the log. Run it on the newest Elixir RC too.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-16: Compile errors or `setup_all` failures reported as a pass
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/560 · https://github.com/KronicDeth/intellij-elixir/issues/1023 · https://github.com/KronicDeth/intellij-elixir/issues/1839
- **Symptom:** a run with a compile error, or a broken `CaseTemplate`, is shown green.
- **Root cause:** treating "no failures" as "passed".
- **Iridis:** `crates/ide-exunit/src/model.rs` (`Outcome`, `Status::Invalid`).
- **Verdict: Covered** (`tests/elixir.rs::compile_errors_are_startup_failures`, `::cancel_mid_run_is_never_a_pass`, `rerun.rs::outcomes_never_report_a_cancelled_or_unfinished_run_as_passed`; fixture `apps/ledger/test/ledger/invalid_test.exs`).
- **Proposed test:** *gated Elixir test* addition: a compile error in `test/support/case.ex` (via `elixirc_paths`). Expect the run's outcome to be a startup failure with the file and line.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-17: The formatter honours `.formatter.exs`, umbrellas and plugins
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/3375 · https://github.com/KronicDeth/intellij-elixir/issues/1138 · https://github.com/KronicDeth/intellij-elixir/issues/2708
- **Symptom:** IDE formatting differs from `mix format`; format on save interferes with rollback.
- **Root cause:** a reimplemented formatter, or formatting outside the buffer.
- **Iridis:** `crates/ide-mix/src/format.rs` (`formatter_for_file`), `crates/ide-ui/src/workspace_format.rs` (applied to the buffer at a checked version; format on save only on Ctrl+S).
- **Verdict: Covered.** The known plugin limitation is documented in `docs/alpha/known-limitations.md`.
- **Proposed test:** none.
- **Severity:** wrong result · **Likelihood:** L. Score 2.

## IEX-18: Mix prompting interactively (install Hex or rebar) inside the IDE
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/1507 · https://github.com/KronicDeth/intellij-elixir/issues/1912
- **Symptom:** a job waits forever on "Shall I install Hex? [Yn]", or fails because rebar3 is not found.
- **Root cause:** a child stdin left open.
- **Iridis:** `crates/ide-mix/src/run.rs:61` and `crates/ide-mix/src/jobs/mod.rs:1087` (stdin null).
- **Verdict: Immune** to the hang. The missing-Hex cause is IEX-01.
- **Proposed test:** see IEX-01.
- **Severity:** hang · **Likelihood:** L. Score 3.

## IEX-19: Watches with side effects re-run at every stop
- **Sources:** https://github.com/KronicDeth/intellij-elixir/issues/1659 · https://github.com/KronicDeth/intellij-elixir/issues/2166
- **Symptom:** evaluating watches crashes the debugger, or the debugged app.
- **Root cause:** evaluation in the paused process, and evaluation with no bounds.
- **Iridis:** `helper/src/iridis_dbg_eval.erl` (a separate process, a deadline kill, trusted folders only).
- **Verdict: Covered** for crashes (`crates/ide-debug/tests/values.rs::trusted_evaluation_watches_options_values_and_logs`, `fuzz.rs`). **Likely** for the side effects: a watch like `Repo.insert!(...)` or `send(pid, …)` runs at each stop, and there is no warning.
- **Proposed test:** *gated Elixir test*: a watch `send(self(), :ping)` across 3 stops. Expect it evaluated once per stop and shown as "evaluated 3 times". Optional: a "re-evaluate on stop" toggle that defaults to off for calls to Repo or GenServer.
- **Severity:** annoyance · **Likelihood:** L. Score 1.

---

## Summary table (in the order above)

| # | ID | Class | Verdict | Severity | Likelihood |
|---|---|---|---|---|---|
| 1 | JB-01 | Failed save truncates the original (also Replace in Files, Hex `mix.exs`, generators) | **Exposed (probe)** | data loss | M |
| 2 | JB-02 | Two saves in flight share one temp file | **Exposed (probe)** | data loss | M |
| 3 | JB-03 | Second process claims live recovery snapshots | **Exposed** | data loss | L–M |
| 4 | JB-04 | Equal mtime and length hide an external change on coarse file systems | Likely (ext4 immune) | data loss | L |
| 5 | JB-05 | Settings reset on unknown header or truncation; per-process lock only | **Exposed** | data loss (settings) | L–M |
| 6 | JB-06 | Tree delete is permanent | Exposed (design) | data loss | L |
| 7 | JB-07 | Long lines and minified files | Unknown | hang | L–M |
| 8 | JB-08 | Saving through a symlink replaces the link | **Exposed (probe)** | wrong result (destructive) | L–M |
| 9 | JB-09 | Option/AltGr characters in terminal and Vim | **Exposed** | wrong result (blocking) | M |
| 10 | IEX-01 | asdf per-version archives (Hex) not applied | Likely | wrong result | M |
| 11 | IEX-02 | NIF and `@on_load` modules under instrumentation | Likely | crash | L |
| 12 | JB-10 | Branch switch outside the IDE, end to end | Covered (unit), e2e gap | wrong result | L–M |
| 13 | JB-11 | No events on mounts; no recheck on activation | Likely | wrong result | L–M |
| 14 | JB-12 | Synchronous save-all on the UI thread | Exposed | hang | L |
| 15 | JB-13 | Same file under two paths | Exposed | wrong result | L |
| 16 | JB-14 | Enter or paste in CRLF files writes LF | Exposed | wrong result | L |
| 17 | JB-15 | Save bypasses a read-only mode | **Exposed (probe)** | wrong result | L |
| 18 | JB-16 | ACLs, xattrs, owner and hard links lost on save | Likely | wrong result | L |
| 19 | JB-17 | Temp files left after a crash | Likely | annoyance | L |
| 20 | JB-18 | Stale `index.lock` | Likely | annoyance | L |
| 21 | JB-19 | Symlinked directories not walked | Exposed (design) | wrong result | L |
| 22 | IEX-03 | Stdlib instrumentation versus evaluation | Unknown | hang | L |
| 23 | IEX-04 | Removed deps linger in the index | Unknown | wrong result | L |
| 24 | IEX-05 | Large `~H` and HEEx highlighting | Unknown | hang | L |
| 25 | IEX-06 | Paths with spaces, Unicode or quotes (no gated run) | Covered (unit) | wrong result | L |
| 26 | IEX-07 | Pathological source (lexer covered; perf and depth gaps) | Covered / gap | hang / crash | L |
| 27 | JB-20 | HiDPI, Wayland and input methods | Unknown | wrong result | L–M (Linux) |
| 28 | JB-21 | Undo across an external reload | Unknown | wrong result | L |
| 29 | IEX-08 | Test names with special characters | Immune (Unix probe) | wrong result | L |
| 30 | IEX-09 | Umbrella root and app with the same name | Covered / gap | wrong result | L |
| 31 | IEX-10 | Toolchain variants (kerl, Nix, vfox, source builds) | Covered / gap | wrong result | L |
| 32 | IEX-11 | IEx run console | Covered / args unknown | wrong result | L |
| 33 | JB-22 | Environment values in run configurations | Unknown | wrong result | L |
| 34 | JB-23 | Commit hooks, signing, case-only renames | Covered | wrong result | L |
| 35 | JB-24 | Line-ending renormalisation when staging | Covered | wrong result | L |
| 36 | JB-25 | Submodules and worktrees | Covered | wrong result | L |
| 37 | JB-26 | Credential prompts | Immune | annoyance | L |
| 38 | JB-27 | Orphaned processes | Covered | annoyance | L |
| 39 | JB-28 | GUI launch environment and noisy shells | Covered | wrong result | L |
| 40 | JB-29 | Rerun failed and tree sync | Covered | wrong result | L |
| 41 | JB-30 | Output attribution with async tests | Covered (design) | annoyance | L |
| 42 | JB-31 | ANSI, CR and stdin in output | Covered | annoyance | L |
| 43 | JB-32 | Trust inconsistencies | Covered | wrong result | L |
| 44 | JB-33 | Cache corruption and reindex at start | Covered | hang | L |
| 45 | JB-34 | Find and Replace correctness | Covered | wrong result | L |
| 46 | JB-35 | Encodings and BOM | Covered | data loss | L |
| 47 | JB-36 | LSP positions, URIs and restarts | Covered | wrong result | L |
| 48 | IEX-12 | Debugger distribution and cookies | Immune | crash | L |
| 49 | IEX-13 | Interpret-everything side effects | Immune | crash | L |
| 50 | IEX-14 | Breakpoint sync, reloads, stale beams | Covered | wrong result | L |
| 51 | IEX-15 | Formatter breaks on new events or diffs | Covered | wrong result | L |
| 52 | IEX-16 | Compile errors shown as a pass | Covered | wrong result | L |
| 53 | IEX-17 | `.formatter.exs` honoured | Covered | wrong result | L |
| 54 | IEX-18 | Mix interactive prompts | Immune | hang | L |
| 55 | IEX-19 | Watch side effects | Covered / Likely | annoyance | L |

## Notes for phase 2
- JB-01, JB-02, JB-08, JB-15 and JB-16 share one root: seven hand-written `write_atomic` copies. One shared helper fixes all five classes and lets one test suite cover them. The helper should resolve symlinks first, use a unique temp name, fsync, and fall back to an in-place write only when the *rename* is refused (and only on Windows). It should check the target's writability and keep ACLs, xattrs and hard links, or fall back for them. `ide-git` (`write.rs:388`) and `ide-index` (`depcache/mod.rs:936`) already avoid the in-place fallback.
- The probe sources are kept at a scratch probe (`probe/src/main.rs`) and can be turned into the ide-doc unit tests for JB-01, JB-02, JB-04, JB-08 and JB-15. The build directory was deleted.
