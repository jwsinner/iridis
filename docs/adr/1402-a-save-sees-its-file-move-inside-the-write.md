# 1402 — A save sees its file move inside the write

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AM, under spec §13.0 · **Tickets:** hardening AM (independent review of batch AK, finding 5) · **Amends:** ADRs 1070, 1380 (decision 4) · **Related:** ADRs 0142, 1252, 1383, 1400

## Context
ADR 1380's order c, another program's move landing inside a save's write (between its
conflict check and its rename: one `fsync`), was fixed in the app only through the watcher:
the rename it reports during the save (`FsChange::Renamed`, put off by ADR 1252) is followed
when the save ends (`follow_rename_reported_during_save`). But the save's own rename makes
the old name again, and the watcher reports a rename only when its old name is gone at the
batch's flush (`watch.rs`, `from_gone`): with the move and the save's rename inside one 50 ms
debounce, inotify's paired rename is dropped and the batch says `Created(a.ex)`,
`Created(b.ex)`. The reviewer measured it at 5, 20 and 40 ms gaps. One local `fsync` is
usually well under 50 ms, so the ordinary race ended with the tab at `a.ex` (the saved
text) and `b.ex` holding the old text: no loss, but the move undone and the file doubled. On
macOS FSEvents never pairs renames, so it was never followed. The crash case
`rename-mid-save` passed only because it holds the save 7 s.

Verified on main (3e7996d) with this batch's crash case `move-mid-save` and its test hook
(`IRIDIS_JOURNEY_MOVE_IN_SAVE`, the only change to main): see Tests. In `ide-doc`,
`tests/strays.rs::a_move_inside_the_write_is_seen_by_the_save` failed on main "the
document stayed at a.ex". **Verdict: confirmed.**

## Decision
1. **The safe writer holds the original file while it writes** (`ide_write::write_with`, Linux
   and macOS): the `stat` of the target it already made becomes an open and an `fstat` of
   the same file (Linux `O_PATH`: no read permission needed, no device opened; macOS
   read-only, non-blocking, no controlling terminal; the watcher ignores opens). After its rename,
   one `fstat` of that handle: a file the rename replaced has no name left (`st_nlink` 0);
   one that still has a name was moved away before the rename. Its name now comes from the
   handle (`/proc/self/fd/N` on Linux, `F_GETPATH` on macOS), checked to be that same file,
   and is returned as `Written::moved_to`. A silly rename of a held file (NFS `.nfsXXXX`,
   FUSE `.fuse_hiddenXXXX`) is not a move. When the original cannot be opened, the writer
   takes its metadata as before and sees nothing. Writes in place (hard links, refused
   renames) open the target by name, so a moved file fails them as before.
2. **ide-doc passes it on** as `SaveDone::moved_to`, in the document's own terms (a project
   opened through a linked folder keeps its names: the nearest folder of the old path whose
   real path holds the new one), only when the save's path was not itself a link.
3. **The tab follows it** before the save is finished (`Editors::heed_save_result`): it
   becomes the tab's pending rename, which `follow_rename_reported_during_save` follows, so
   ADR 1380's `Finished::Moved` makes the save at the new name and puts the copy at the old
   name away (ADR 1400). Only a move that stays in the project is followed (with no folder
   open: one within the same folder); a file moved out of it (to a trash, another project)
   is not, and the save stays at the old name, as before. A rename the watcher already
   reported wins. Ctrl+S, Save All, the settle at a quit or a system end, and
   `Document::save` (which moves the document itself; `save_all_blocking` moves the tab
   after it) all do this.
4. **Windows is unchanged** (no handle is held there: a rename over a file this process holds
   open fails without POSIX rename semantics, which FAT and many network drives lack, and
   would turn ordinary saves into in-place writes). On Windows a move inside a save is
   followed when the watcher pairs it (ReadDirectoryChangesW does, unless the save made the
   old name again inside one debounce); the founder checks it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A handle on the original from the start of the write; after the rename, its link count and name (chosen)** | The `stat` becomes `open` + `fstat`; one more `fstat` and a `close` after the rename (+3 syscalls, no extra path lookup, no hash or read; an ordinary 4 KB save's minimum 2.86–2.95 ms on both main and this branch, a 50 MB save no slower: `docs/progress.md`, batch AM) | One check in the one writer; works whatever the watcher reports, macOS included | The tab follows the move | Linux and macOS only |
| B. Report a paired rename whose old name exists again (`watch.rs`) | None on a save | The batch usually arrives after the save ended (50 ms debounce), so the tab must be re-homed after the fact, with the pre-save stamp kept | Linux and Windows only; never macOS | Changes every consumer of `Renamed` (tree, Expert, Git) |
| C. Pair `Created` + `Created` by the old inode in the editor | One `stat` per created path in a batch during a save | The document must keep its file's identity from before each save; batches arrive late (as B) | Follows on macOS too | Many candidates in a big batch (a checkout) |
| D. `renameat2(RENAME_EXCHANGE)` / `renamex_np(RENAME_SWAP)` and inspect what came back | One extra `unlink` per save | Platform-specific renames in the one writer; the name the file moved to is still unknown | — | Some file systems refuse the exchange |
| E. Do nothing; the race is rare | — | — | The move is undone and the file doubled, silently | — |

## Tests
- `ide-write` `tests/faults.rs::a_move_inside_the_write_is_reported` (a hook moves the
  file just before the rename; `moved_to` names where it went) and
  `a_write_names_the_file_it_made` (a replaced file is not "moved").
- `ide-doc` `tests/strays.rs::a_move_inside_the_write_is_seen_by_the_save` (main: "the
  document stayed at a.ex"; now the document is at `b.ex` with the saved text, unchanged on
  disk, and `a.ex`'s copy is in the test trash) and
  `a_move_seen_by_the_save_keeps_the_projects_names` (a linked project folder).
- New crash case `move-mid-save`: Ctrl+S held 20 ms inside its write, the file moved by
  "another program" (the test hook) at the start of the hold. **Main with only the hook:**
  see `docs/progress.md` (batch AM). **Now:** the tab is clean at `money_moved.ex` 0.7 s
  after Ctrl+S, the moved file has the saved text, no file at the old name, the copy is in
  the scratch trash, nothing asked, nothing offered at the next start.
- `rename-mid-save` (Rename… in Iridis during a 7 s hold) still passes.
