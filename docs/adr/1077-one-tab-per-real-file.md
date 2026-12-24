# 1077 — One tab per real file

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (JB-13, VSC-11) · **Related:** ADRs 1071, 1073

## Context
Tabs were matched by the path they were opened with. One file could get two tabs, and two
documents with their own undo, dirty state and saves:

- a symlink and its target, for example `lib/shared/` linked into two apps;
- `a/../b`;
- a stack trace's path and the tree's.

Typing in one left the other stale, and saving the stale one reverted the other's edits.
The conflict check stopped a *silent* overwrite, but asked the user to choose between two
copies of their own work.

## Research
- **VS Code** keys documents by URI. It has open reports of the same file under two paths
  (#161743 on case variants, #126746 on symlinked folders), and resolves symlinks only in
  some places.
- **IntelliJ**'s VFS keys files by canonical path. Opening a link opens the target's
  document, so one file has one document.
- **Vim:** `:e` of a link to an open buffer's file reuses the buffer (Vim compares the
  resolved name, and the inode where available).

## Decision
- When a file is opened, its real path (`fs::canonicalize`: links and `..` resolved) is
  computed on the background thread that reads it, and kept with the tab.
- A new open whose real path matches an open tab activates that tab, going to the requested
  line, instead of opening a second document. The tab keeps the path it was first opened
  with: the user sees the name they chose.
- A file whose real path can't be resolved (deleted meanwhile) matches by path only, as
  before.
- **Case variants on macOS:** `canonicalize` (`realpath`) returns the name as stored on
  APFS, so `lib/Foo.ex` and `lib/foo.ex` match there. This is untested on Linux, so it's a
  check for the founder's Mac.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Match tabs by real path, computed while reading** | one `realpath` per open, off the UI thread | small, in `insert_tab` | one tab, the user's chosen name | — |
| B. Canonicalize every path everywhere (tree, LSP, search) | a `realpath` per tree entry | large change across crates | the tree would show target paths, not the user's layout | out of the hardening window's scope |
| C. Match by inode (dev, ino) | a `stat` per open | not portable to Windows the same way | the same as A | inodes are reused after delete |

## Tests
`crates/ide-ui/src/editor/mod.rs` `file_safety_tests`: a link, its target and an `a/../b`
path share one real path.

The journey `save-then-quit` opens a symlinked file through the tree's path and saves it:
the link stays a link.
