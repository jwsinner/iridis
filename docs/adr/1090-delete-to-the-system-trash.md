# 1090 — Delete moves to the system trash through the OS's own APIs; no `trash` crate; never a copy

**Status:** accepted (supersedes 0146's "no trash yet")
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch J, under spec §13.0; asked for by the founder ("move deletes to the system trash and allow undo if possible") · **Tickets:** hardening J, JB-06 (im3 catalogue), VSC-19 (im1) · **Related:** ADRs 0146, 1091, 1092, 1093

## Context
`DeleteRequest::confirm` called `remove_dir_all` after a confirmation dialog. JB-06 rated
this as data loss by design: a slip on Del removes untracked work, with no trash and no
local history. The founder asked for deletes to go to the system trash, with an Undo.

## Research
- **VS Code.** `files.enableTrash` is on by default. Explorer deletes go to the OS trash
  through Electron's `shell.trashItem`. If that fails, it asks whether to delete
  permanently instead. Explorer has its own undo stack for file operations (1.52+): Undo
  acts on the explorer when it has focus, and on the editor otherwise. On macOS, items it
  trashes lack Finder's Put Back (issue reported, marked upstream).
- **IntelliJ.** Delete on a file runs Safe Delete (usage search) and removes the file.
  The safety net is Local History, not the OS trash (JB-06's sources IJPL-251529 and
  IJPL-244485).
- **Zed** (issue discussions and docs only, never its source). #7228 asked for Cmd+Delete
  to trash rather than delete; #10875 made trash the default for Backspace and Delete in
  the project panel. The project panel's undo covers trash, restoring from the system
  trash. On remote hosts without a trash, trash fails rather than deleting.
- **Finder.** Move to Trash (⌘⌫) asks nothing; ⌘Z puts the item back; Delete Immediately
  (⌥⌘⌫) asks and warns that it can't be undone. **Explorer (Windows 10/11).** Delete goes
  to the Recycle Bin without asking; Ctrl+Z undoes it; Shift+Del asks. On network drives
  there is no Recycle Bin, and it warns that the delete is permanent.
  **GNOME Files.** Delete goes to the trash, with an Undo toast. When an item can't go to
  the trash, it asks "Delete permanently?".
- **The `trash` crate** (5.4.2, MIT). Linux: freedesktop, and it pulls `jiff` (with the
  tz database), `urlencoding` and `libc`; a `portal` feature adds `zbus`. macOS:
  `objc2-foundation` 0.3.2. Windows: `windows` 0.62. `delete()` returns nothing that
  identifies the trashed item. Restore is `os_limited::restore_all` on Linux and Windows
  only, with items found by listing the whole trash (`os_limited::list`), which is O(trash)
  and ambiguous for repeated deletes of the same path. macOS has no restore.
- **OS APIs.**
  - macOS: `NSFileManager trashItemAtURL:resultingItemURL:error:` returns the item's URL
    in the Trash, so Undo is a rename back.
  - Windows: `IFileOperation::DeleteItem` with `FOFX_RECYCLEONDELETE`. Its progress sink's
    `PostDeleteItem` returns the recycled item (`$R…`, with its `$I…` record); a null item
    means it was destroyed, not recycled. Network and removable drives have no Recycle Bin.
  - Linux: the freedesktop.org Trash spec 1.0 (ADR 1091).
- **What is already in our graph:** gpui pulls `objc2-foundation` 0.3.2 (with
  `NSFileManager`, `NSURL`, `NSError`, `NSString`) and `windows` 0.62.2 (with
  `Win32_UI_Shell`, `Win32_System_Com`, `Win32_Storage_FileSystem`) and `windows-core`
  (`#[implement]`). We already have `rustix` and `libc` on Linux.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Call the OS APIs from one `ide-fs::delete` module; our own freedesktop code** | A rename; restore is a rename back from a path we hold, O(1) | **Zero new crates**; ~600 lines we own; Linux tested end to end | Undo on all three OSes; Finder and Explorer show the items | Windows and macOS code is type-checked here, run by the founder |
| B. The `trash` crate | Restore lists the whole trash | +4 crates on Linux (jiff, tz data, urlencoding, …) | No restore on macOS: Undo would be Linux and Windows only | Its cross-device rules aren't ours to choose |
| C. Mixed: `trash` on Linux and Windows, our own on macOS | B's listing on two OSes | Two models of an item | Like A | Two code paths to keep straight |
| D. An Iridis-held undo area (move to `<data>/trash`) | A rename on the same device only | Small | Not in the OS trash: Finder and Explorer don't show it; users can't find it | Unbounded disk use we must purge |

## Decision
**A.**
- `ide_fs::delete` is the only module that removes anything:
  - `request_delete` (counts, deletes nothing);
  - `DeleteRequest::trash(&Trash) → TrashedItem`;
  - `DeleteRequest::delete_permanently()` (was `confirm()`), only after the user says so;
  - `Trash::restore(&item, RestoreTo::{Original, Beside})`.
- `ops::{DeleteRequest, request_delete}` are re-exported for existing callers.
- **Never a copy.** Trashing is a rename on the item's own device. If the trash would be on
  another device, there is no trash, it can't be written, or permissions refuse the move,
  `TrashError::Unavailable(reason)` is returned and nothing has changed. The UI then asks
  "Delete Permanently?" and says why (ADR 1092), as VS Code and GNOME Files do. A big folder
  is never copied without telling the user. We never copy at all: a rename is atomic and
  instant, a copy is neither.
- Symlinks and junctions are trashed, restored and deleted as links (`symlink_metadata`;
  `fileURLWithPath` and `SHCreateItemFromParsingName` don't resolve them; Linux renames the
  link).
- Restore never overwrites (`RENAME_NOREPLACE` on Linux). An occupied path is
  `RestoreError::Occupied`. `RestoreTo::Beside` picks `name (restored).ext`, then
  `name (restored 2).ext`. Missing parent folders are made again, as Put Back does.
- **Windows.** Only fixed drives are trashed; others are `Unavailable` before anything is
  touched. Flags: `FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE |
  FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO`. `FOF_WANTNUKEWARNING` keeps
  Windows' own "delete permanently?" warning for an item too big for the bin. If the user
  accepts it, `TrashError::DeletedPermanently` is reported. Restore renames `$R…` back
  (same volume) and removes its `$I…` record. If the rename is refused, `IFileOperation`
  moves it instead.
- **macOS.** `trashItemAtURL:resultingItemURL:error:` inside an autorelease pool, on the
  background thread. Restore renames the resulting item back. Finder's Put Back record
  isn't written (as for VS Code). Iridis's Undo is the way back; in Finder the user drags
  the item out.

## Dependency tree
**No new crates** (`Cargo.lock` gains only edges from `ide-fs`):
- Linux: `libc` 0.2.191 (`localtime_r`); `rustix`'s `process` feature (`getuid`), which
  is already on in the graph.
- macOS: `objc2` 0.6.5 and `objc2-foundation` 0.3.2, features `std`, `NSError`,
  `NSFileManager`, `NSString`, `NSURL`, all already enabled by gpui. There is no build
  script and no SDK: `cargo xtask check-macos` type-checks it on Linux.
- Windows: `windows` 0.62.2 (features `Win32_Foundation`, `Win32_Storage_FileSystem`,
  `Win32_System_Com`, `Win32_System_WindowsProgramming`, `Win32_UI_Shell`,
  `Win32_UI_Shell_Common`, all already enabled by gpui) and `windows-core` 0.62.2.

`cargo deny check` needs no change to `deny.toml`.

## Consequences
- The module lifts the hot-crate formatting rule for itself
  (`#![allow(clippy::disallowed_macros)] // HOT-OK`). It runs once per user action, off
  the UI thread.
- Tests: 12 integration tests in `crates/ide-fs/tests/trash.rs` on Linux, and unit tests
  for the info format, name escaping and Windows `$I` naming. They cover files, folders,
  links (target untouched), names with spaces, Unicode and `%`, name collisions,
  restore to an occupied path, restore after the trash was emptied, another mount (a fake
  topdir and a real tmpfs), and unavailable trash.
- On macOS and Windows the code is type-checked here (check-macos, xwin clippy). The
  founder runs it with the check steps in `docs/demo/README-macos.md` and
  `README-windows.md`.
