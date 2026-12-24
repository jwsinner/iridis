# 1070 — One safe writer for every file the user owns (`ide-write`)

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (VSC-02, VSC-14, JB-01, JB-15) · **Related:** ADRs 0261, 0711, 1071–1079, 1100

## Context
Issue mining (ADR 1100) found that a failed save destroys the file. Seven writers had their
own copy of "temp file, `sync_all`, rename", and five of them fell back to writing the target
in place after *any* error:

- editor saves (`ide-doc`);
- conflict-checked writes (`ide-fs`);
- Replace in Files for files not open in an editor (`ide-search`);
- Hex `mix.exs` edits (`ide-hex`);
- generator and refactoring output (`ide-mix`).

The fallback opened the target with `truncate(true)` and wrote again. When the first write
failed for lack of space, the second failed the same way, after the truncation. The probe
(the catalogue's JB-01, reproduced here): an 88,000-byte file saved as 90,000 bytes under a
32,768-byte size limit ended as the first 32,768 bytes of the *new* text. For Replace in
Files and `mix.exs` no buffer holds the text: it was gone.

Other defects in the same copies:
- the temporary file was named `.<name>.iridis-save-<pid>`, with no counter, so two saves in
  one process shared it (VSC-01, ADR 1073);
- three writers used a fixed `.tmp` name, shared across processes (VSC-14);
- none of them fsynced the folder after the rename;
- the settings writer had its own copy (ADR 1076).

## Research
- **VS Code** writes user files in place by default (open, truncate, write). Links, hard
  links and metadata survive, but a write that fails part-way leaves a truncated file; its
  reports of empty files after a full disk or a crash say as much. Its atomic option, used
  for its own state and settings, writes a sibling file and renames it.
- **IntelliJ**'s "safe write" (on by default) writes a temporary sibling and renames it,
  falling back to an in-place write when the rename cannot be used. The JetBrains reports in
  JB-01 (IJPL-251614, IJPL-78868) are that fallback losing the file after a failed write.
- **Vim** with `backupcopy=auto` writes a new file and renames it, unless renaming would
  lose something (a hard link, a symlink, an owner it cannot set); then it copies a backup
  first and overwrites in place. `writebackup` keeps that backup until the write succeeds.
- **Emacs** with `file-precious-flag` writes a temporary file and renames it;
  `backup-by-copying-when-linked` copies instead of renaming for linked files.
- **POSIX:** `rename(2)` is atomic for a reader of the target. The new name reaches the disk
  only once the folder is synced: without `fsync` on the folder a power cut after the rename
  can bring back the old name or, on some file systems, an empty file.
- **Windows:** `std::fs::rename` is `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`. It fails with
  `ERROR_SHARING_VIOLATION` (32), `ERROR_LOCK_VIOLATION` (33) or `ERROR_ACCESS_DENIED` (5)
  when another program (a virus scanner, an indexer, another editor) holds the target
  without `FILE_SHARE_DELETE`. These are usually gone within milliseconds.
- **Inside Iridis:** `ide-git/src/write.rs` and `ide-index/src/depcache` already wrote
  correctly (unique temp, no in-place fallback). They were the model.

## Decision
- **A new leaf crate, `ide-write`**, that every writer of a user's file calls: `write(path,
  bytes, opts)` or `write_with(path, opts, fill)`. It can't live in `ide-fs`, which depends on
  `ide-doc` (ADR 0261 set the same precedent for `ide-mixlock`). Its dependencies are `std`
  and, on Unix, `rustix` (already in the tree).
- **What a write does:**
  1. Resolve a symbolic link on the last component (ADR 1071).
  2. Refuse what must not be replaced: a write-protected file (`PermissionDenied` with a
     `ReadOnlyFile` payload; `is_read_only_file` lets the caller offer "Make Writable and
     Save") or anything that is not a regular file. Nothing is touched.
  3. Write the whole content to a temporary sibling named `.<name>.<tag>-<pid>-<seq>`,
     opened with `create_new`, so the name is unique per write and per process. Carry over the
     owner, group, mode and extended attributes (ADR 1071), then `fsync` it. A full disk, a
     quota, a size limit or an I/O error fails here, and the target is untouched.
  4. Rename it over the target, then `fsync` the folder (Unix, best effort).
  5. Write in place only when renaming can't keep the file what it was (hard links; an
     owner or attribute that could not be carried) or when the rename itself is refused
     (the Windows codes above after retries of 10, 20, 40 and 80 ms; on Unix `EBUSY`, `EXDEV`,
     `ENOTSUP`, `EPERM`/`EACCES`). The in-place copy is made from the synced temporary file, so
     the content is known to fit. It writes from offset 0, sets the length after the bytes,
     and never truncates first. If even that fails part-way, the full copy is renamed over the
     target if renaming is possible. Otherwise the copy is kept, and the error says where.
- **Error text** for the UI comes from `ide_write::describe`:
  - "the disk is full";
  - "the disk quota is used up";
  - "the file is too large for this disk or a size limit";
  - "the disk is mounted read-only";
  - "the file is read-only";
  - "the file is in use by another program".

  Editor saves show "Couldn't save money.ex: the disk is full." and "Your edits are still in
  the editor." The tab stays dirty.
- **Writers moved to it** (tag in the temp name):
  - editor saves `iridis-save` (ide-doc), conflict-checked writes `iridis-save` (ide-fs);
  - Replace in Files `iridis-replace`, Hex `mix.exs` `iridis-hex`;
  - generators and refactorings `iridis-gen` (with the executable bit for new scripts);
  - git discard `iridis-git`;
  - shell profiles `iridis-profile`, run configurations `iridis-runs`;
  - settings `iridis-settings`, the keymap import `iridis-import`.
- **A folder Iridis can't create files in** (the file is writable, its folder isn't): the
  save is refused with "cannot create a temporary file in … ; the file was not touched".
  An in-place write without a full copy elsewhere is the failure this ADR removes, so there
  is no in-place fallback for this case. Vim writes in place here; that difference is listed
  as a known limitation.
- **Fault injection for tests** (feature `fault-inject`, off in the product), keyed by path:
  - refuse the rename;
  - fail the temporary write after n bytes;
  - fail the in-place write after n bytes;
  - run a hook just before the rename;
  - `in_child` runs a test in a child process, and `limit_file_size` sets `RLIMIT_FSIZE`
    with `SIGXFSZ` ignored, a full disk that needs no privileges.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One crate, temp + fsync + rename + folder fsync, in place only when renaming can't keep the file** | one more `fsync` (the folder) per save, measured below | one tested path for ten writers | one error text everywhere | a folder Iridis can't write to refuses the save |
| B. Fix each copy where it is | the same | seven copies to keep equal; the bug came from copies drifting | uneven messages | the next writer copies the wrong one |
| C. Write in place always (VS Code's default) | fastest | keeps links and metadata for free | — | a failed or interrupted write loses the file: the class this batch closes |
| D. Rename only, never in place | the same as A | simplest | — | breaks hard links and Windows files held by a scanner; loses owners it can't carry |
| E. Backup copy, then in place (Vim's `backupcopy=yes`) | copies the old file on every save | a backup file to clean up | backup files in the tree | still in place; the backup is a second file that can be left over |
| F. `O_TMPFILE` + `linkat` (Linux) | the same as A | Linux only; `linkat` can't replace an existing name | — | needs the rename anyway |

## Consequences
- **Save latency** (release, ext4 on LVM, two interleaved rounds at load 20,
  the host shared with other builds). The folder `fsync`, which forces an ext4 journal
  commit, accounts for most of the difference. Saves run off the UI thread, so typing isn't
  affected, but Ctrl+S then quit waits that much longer.

  | Save | main p50 / p95 | branch p50 / p95 |
  |---|---|---|
  | 10 KB, 200 saves | 1.75 / 4.17 ms, then 2.28 / 7.35 | 3.14 / 6.18 ms, then 4.28 / 9.24 |
  | 1 MB, 50 saves | 4.67 / 5.91 ms, then 7.74 / 12.48 | 6.10 / 8.49 ms, then 9.75 / 15.52 |
- `ide-git` and `ide-index`'s correct writers: `ide-git` moved to `ide-write` (one fewer
  copy); `ide-index`'s depcache writes its own cache files, not the user's, and stays.
- Temporary files left by a crash mid-save now carry the tag, pid and sequence. A sweep of
  stale ones (JB-17) is not done: after a failed in-place write the kept file may be the
  only copy of the text, and it must not be deleted unseen.
