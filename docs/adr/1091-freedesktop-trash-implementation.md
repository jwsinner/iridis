# 1091 — Linux trash: the freedesktop.org Trash spec 1.0, own implementation, `.Trash-$uid` on other mounts

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch J, under spec §13.0 · **Tickets:** hardening J · **Related:** ADRs 1090, 1092

## Context
ADR 1090 chose to implement the freedesktop trash ourselves rather than take the `trash`
crate. The spec leaves some choices open: what to do on other mounts, name collisions,
relative paths and the `directorysizes` cache.

## Research (spec 1.0, and GLib's GIO as the reference implementation)
- **Home trash:** `$XDG_DATA_HOME/Trash` (default `~/.local/share/Trash`), with `files/`
  and `info/`. Implementations "SHOULD" create it if it is missing. Paths in it are
  absolute.
- **Other mounts:** `$topdir/.Trash/$uid` if `$topdir/.Trash` exists, is not a symlink and
  has the sticky bit (an administrator made it). Otherwise `$topdir/.Trash-$uid`, created
  by the user if missing. A `.Trash` that fails the checks "MUST NOT" be used. `Path` may
  be relative to `$topdir` there, so removable media work under another mount point.
- **Locking:** the info file is created first with `O_EXCL` (the lock against other
  trashing programs), then the item is moved. `Path` is RFC 2396 escaped. `DeletionDate`
  is `YYYY-MM-DDThh:mm:ss` in local time.
- **Copying:** the spec allows copying to the home trash when the topdir trash can't be
  used. GIO doesn't do that: it fails with "Unable to find or create trash directory" and
  Files asks "Delete permanently?".
- **`directorysizes`:** a cache that implementations "may" keep. File managers recompute
  missing entries.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Spec as written: home trash on the home's device, else topdir `.Trash/$uid` → `.Trash-$uid`; never copy; info first with `O_EXCL`; `.2`, `.3` on collision; relative `Path` in topdir trashes** | A rename; a few `stat`s to find the mount top | Small (~400 lines); every rule tested with a fake topdir and a real tmpfs | Files, Dolphin and `gio trash --list` show the items | Topdirs the user can't write (e.g. a root-owned `/mnt/data`) have no trash: asked |
| B. Fall back to copying into the home trash | A copy of a whole folder across devices | Copy plus delete, half-done on failure, progress UI | Always trashes | Slow, not atomic: rejected (founder rule: never lose files) |
| C. Home trash only | Like A | Smaller | Other drives always ask | Diverges from every Linux file manager |

## Decision
**A.**
- **Which trash.** Same device as the home trash (the nearest existing ancestor of
  `$XDG_DATA_HOME/Trash`) → the home trash, with an absolute `Path`. Otherwise: the mount
  top is the highest ancestor of the item's resolved folder on the same device. Then
  `$topdir/.Trash/$uid` (sticky, real dir, ours), else `$topdir/.Trash-$uid`, with
  `Path` relative to `$topdir`.
- **Ownership.** Every trash directory we make is 0700. One that exists must be a real
  directory owned by us. Info files are 0600.
- **Never a copy.** The trash's `files/` must be on the item's device. A rename failing
  with `EXDEV`, `EACCES`, `EPERM` or anything else removes the info file we wrote and
  returns `Unavailable`.
- **Names.** `files/<name>`, then `<name>.2`, `<name>.3` (as GIO does). Names are cut so
  `<name>.trashinfo` fits 255 bytes. An entry in `files/` without its info file (another
  program's half-done trash) is skipped, not overwritten.
- **`IRIDIS_TRASH_DIR`** replaces the home trash, for tests and the journeys (which never
  touch the user's trash). The trash journey sets a scratch `XDG_DATA_HOME` instead, to
  exercise the spec's own lookup. `XDG_DATA_HOME` isn't set for every journey because mise
  and Mix read it too.
- **No `directorysizes`** entry: it is optional, and file managers recompute it.
- Restore is a rename back (`RENAME_NOREPLACE`), then the info file is removed.

## Consequences
- `crates/ide-fs/tests/trash.rs` tests the rules: an administrator's `.Trash` with and
  without the sticky bit, a `.Trash` that is a symlink (never used), a read-only topdir
  (Unavailable, nothing changed, nothing left in `info/`), and a real tmpfs at `/dev/shm`
  (its `.Trash-$uid` is made and removed by the test; skipped if one exists). `Trash::at`
  points every test at a scratch home trash.
- Not covered: a trash dir on a file system without `RENAME_NOREPLACE`. Our rename falls
  back to check-then-rename there, as `ops::move_to` does.
