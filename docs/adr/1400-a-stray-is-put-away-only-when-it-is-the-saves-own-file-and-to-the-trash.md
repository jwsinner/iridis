# 1400 — A save's stray is put away only when it is that save's own file there, and to the trash

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AM, under spec §13.0 · **Tickets:** hardening AM (independent review of batch AK, findings 1 and 2) · **Amends:** ADR 1380 (decision 2) · **Related:** ADRs 0146, 1070, 1090–1092, 1151, 1382, 1402

## Context
ADR 1380 made a save that wrote its document's old name after the file moved (order c)
write the saved text where the file is now, then remove the file it had left at the old
name, the "stray", "if it is still exactly what that save wrote". `remove_stray` decided
"ours" by a path that differs, and the same length, hash and modification time, read
through `fs::metadata`, which follows links. It never asked whether the file at the old
name *is* the file the save wrote. Four files pass that test and are not strays:

| At the old name | Why it passed | What `remove_file` did |
|---|---|---|
| The document's file itself under another name: a case-only rename on APFS or NTFS (`Money.ex` → `money.ex`), or a tab handed an alias path (`retarget`, `move_tab`, a linked folder) | Same file, so same bytes and time | Removed the **only copy**; the document ended clean |
| A hard link the user made (`mv a.ex b.ex; ln b.ex a.ex`) | Same file | Removed the user's name |
| A symbolic link the user left (`ln -s b.ex a.ex`) | `metadata` read the target | Removed the link |
| A fresh file someone wrote with the same bytes on a coarse clock (FAT 2 s, HFS+ and SMB 1 s) | Same bytes, same whole-second time | Removed the user's file |

The case-only rename is latent in the app today (the watcher does not report one, ADR 1380's
FSEvents note), but it is one `retarget` away. Verified on main (3e7996d) with this batch's
`ide-doc` `tests/strays.rs`, the case-insensitive volume simulated by a linked folder (no
FUSE `ciopfs` here and no root): `the_moved_file_under_its_old_name_is_never_put_away`
failed "the only copy was removed"; `a_hard_link_left_at_the_old_name_is_kept` "the
user's hard link a.ex was removed"; `a_symlink_left_at_the_old_name_is_kept` "the user's
link a.ex was removed"; `a_fresh_file_with_the_strays_bytes_and_time_is_kept` "a file
someone wrote at a.ex was removed". **Verdict: confirmed** (all four).

## Decision
1. **A save records the identity of the file it wrote** (`SaveDone::id`, from
   `ide_write::Written::id`): device, inode and status-change time on Linux and macOS,
   volume serial number and file id on Windows (`GetFileInformationByHandleEx(FileIdInfo)`,
   the 128-bit id ReFS needs; `GetFileInformationByHandle`'s 64-bit index where that fails).
   The change time is part of it because ext4 and tmpfs give a removed file's inode number
   to the next file made (this batch's own test caught it: 5 of 12 runs of
   `a_fresh_file_with_the_strays_bytes_and_time_is_kept` reused the stray's inode); it also
   changes when anything is done to the file's name, links or metadata since, which then
   counts as the user's. NTFS ids carry a sequence number and are not reused. The identity
   is read from the written file's own handle, from metadata the writer already reads on
   Unix: no extra call on an ordinary save.
2. **The stray is put away only if all hold** (`put_away_stray`):
   - the file at the old name, not following a link there (`ide_write::entry`,
     `symlink_metadata`), is a regular file with exactly one name and the identity the save
     recorded;
   - the file now at the document's path is **not** that file (else it is the document's
     file under another name);
   - it still holds exactly what the save wrote (length, hash and modification time, as
     before).
   Anything else at the old name is the user's and is left alone, with nothing to report: it
   is not ours. A save result whose identity is unknown (a save that wrote nothing and was
   restamped where its file moved, ADR 1382) puts nothing away.
3. **Put away means the system trash, never `remove_file`.** ide-doc cannot reach ide-fs
   (ide-fs depends on it), so the app gives it a bin once at start:
   `ide_doc::set_stray_bin(ide_fs::delete::stray_to_trash)` (ide-fs's delete module stays
   the one module that removes anything, ADR 1090). `stray_to_trash` takes a regular file
   only and uses the trash code Move to Trash uses (freedesktop trash on Linux, the Finder
   Trash on macOS, the Recycle Bin on Windows): a rename on the item's own file system,
   never a copy.
4. **When the trash cannot take it, or no bin was given** (tests, tools), the stray is
   **left** where it is and reported (`SaveDone::stray_left`): the log says "was left at
   its old name: it could not go to the trash", and Ctrl+S's notice adds "a copy was left
   at money.ex (it could not go to the Trash)". A duplicate is never worth a removal that
   cannot be undone.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Identity, one name, not the new file, same bytes and time; then the trash (chosen)** | Nothing on an ordinary save (identity from metadata already read); two `lstat`s and a trash rename only for a stray, which needs a move inside a save | One rule in one function; ide-doc stays free of ide-fs | A mistake can be undone from the Trash | The trash folder gets a copy now and then (a byte-for-byte duplicate of the saved file) |
| B. Identity checks, then `remove_file` | Same, a little faster for the stray (one unlink instead of a rename and a `.trashinfo`) | Same | — | A wrong identity (a network file system that reuses inode numbers, a FUSE file system with synthetic ones) removes a file for good |
| C. Never put strays away, only report them | None | Simple | A duplicate module in `lib/` after every such race: Mix warns or fails on the redefined module until the user deletes it | — |
| D. Compare by canonical path (`canonicalize`) instead of identity | One `realpath` per stray | — | — | Misses hard links and case-insensitive names (`realpath` keeps the case asked for on macOS) |

What identity cannot tell apart: on FAT and exFAT (no change time; Linux's inode numbers
there come from the directory entry), a file someone writes at the old name with exactly
the saved bytes within the same 2-second tick as the save looks like the stray. It then goes
to the trash, from where it can be put back, and its bytes are at the document's path
anyway: nothing is lost.

Speed of the trash, for the record: on Linux it is a `rename` into
`$XDG_DATA_HOME/Trash/files` when that is on the stray's file system, else into the mount's
`.Trash-$uid`, plus a small `.trashinfo` file; never a copy across file systems (that is
`Unavailable`, and the stray is left). The stray is the size of the saved file, so even a
copy would be bounded, but none is ever made.

## Tests
- `ide-doc` `tests/strays.rs` (each failed on main as above, passes now):
  `the_moved_file_under_its_old_name_is_never_put_away` (a linked folder as the alias),
  `a_hard_link_left_at_the_old_name_is_kept`, `a_symlink_left_at_the_old_name_is_kept`,
  `a_fresh_file_with_the_strays_bytes_and_time_is_kept`; and the stray that is ours still
  goes, to the test bin: `a_move_inside_the_write_is_seen_by_the_save` (the copy is in
  `.trash/` with the saved text).
- `tests/save_safety.rs::a_save_written_after_its_file_moved_reports_the_stray_it_cannot_put_away`
  (ADR 1380's order c with no bin: the stray is left, `stray_left` names it).
- `ide-write` `tests/faults.rs::a_write_names_the_file_it_made` (the written id is the
  file's at the path; a rename makes a new file).
- `ide-fs` `tests/trash.rs::a_saves_stray_goes_to_the_trash_and_only_a_file_does`.
- Crash case `move-mid-save` (ADR 1402): the copy at the old name is in the scratch trash
  with the saved text.
- A real case-insensitive volume is the founder's: "Saves and moves (hardening AM)" in
  `docs/demo/README-macos.md` and `README-windows.md`.
