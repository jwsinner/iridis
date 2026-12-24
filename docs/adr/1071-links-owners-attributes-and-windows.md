# 1071 — Symbolic links, hard links, owners, attributes and Windows in the safe writer

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (VSC-03, JB-08, JB-16, ZED-02) · **Related:** ADRs 1070, 1077

## Context
A rename replaces the directory entry: whatever the old entry was, the new one is a fresh
regular file. On main, every writer renamed over the path it was given. So:

- saving `lib/shared.ex`, a link into a shared folder, replaced the link with a copy, and
  the shared file never changed (JB-08, ZED-02; VS Code #194856 for a symlinked
  `settings.json`);
- a file with two hard links was split in two;
- the owner and group became the saving user's (a file shared through a group lost it);
- extended attributes were dropped: on Linux that includes POSIX ACLs and SELinux labels,
  on macOS Finder tags and quarantine flags.

## Research
- **Vim:** `backupcopy=auto` writes in place when the file is a symlink, has more than one
  hard link, or its owner, group or ACL couldn't be set on a new file.
- **Emacs:** writes the link's target (`file-truename`), and copies instead of renaming
  for linked files.
- **IntelliJ:** writes through the link's resolved path; its safe write keeps attributes on
  macOS and Windows; hard links are written in place.
- **VS Code:** writes user files in place (links and metadata kept). Its atomic writer
  resolves the link first since #194856.
- **Linux:**
  - ACLs are the `system.posix_acl_access` and `system.posix_acl_default` attributes, so
    copying attributes copies them.
  - `security.selinux` is set by policy for a new file and can't always be copied
    unprivileged.
  - `fchown` to another owner needs privilege; to another of the user's groups it doesn't.
- **macOS:**
  - Finder tags are `com.apple.metadata:_kMDItemUserTags`, and quarantine is
    `com.apple.quarantine`, both extended attributes.
  - `com.apple.provenance` is set by the system.
  - ACLs are not extended attributes there (`acl_get_file` would be needed).
- **Windows:**
  - Rename replaces the file: the target's ACL, its alternate data streams and the hidden or
    system attribute don't carry over.
  - `ReplaceFileW` keeps most of them but fails in other ways (it needs a backup name, and
    doesn't work across volumes).

## Decision
- **Symbolic links:** the last path component is resolved before anything else (up to 40
  hops, a relative link resolved against its own folder, a loop an error). The target is
  written, and the link stays a link. A dangling link creates its target (Vim and Emacs do
  the same). The temporary file goes next to the *target*, so the rename stays in one folder
  and one file system.
- **Hard links** (`nlink > 1`): written in place from the synced temporary copy (ADR 1070,
  step 5). Every name sees the new text. If the in-place write fails part-way, the full copy
  is renamed over this name: the text is whole, the link is broken, and nothing is lost.
- **Owner and group:** `fchown` of the temporary file to the target's owner and group. If
  that fails (another user's file in a shared folder), the write goes in place, so the file
  keeps them.
- **Mode:** the target's mode bits are set on the temporary file. A new file gets the
  default (`0o666` less the umask), or `0o777` less the umask for scripts generators mark
  executable.
- **Extended attributes** (Linux and macOS, through `rustix`): each attribute is listed,
  read and set on the temporary file. If one can't be set, the write goes in place, which
  keeps it. ACLs come along on Linux. Labels the system assigns (`security.selinux`,
  `com.apple.provenance`) are skipped and don't force an in-place write.
- **Windows:** rename with short retries, then in place when the rename is refused
  (ADR 1070). The read-only attribute is refused like a read-only Unix file. ACLs, alternate
  data streams and the hidden and system attributes don't carry over on a rename; this is a
  known limitation, with `ReplaceFileW` the next step if testers rely on them.
- **Not carried:** macOS ACLs (not extended attributes), and the file's birth time. A file
  owned by another user in the user's own folder is written in place (it keeps its owner).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Resolve links; carry owner, mode and attributes; in place when they can't be carried or for hard links** | a few syscalls per save; attributes listed once | one place, unit-tested with links, hard links, groups and attributes | — | in-place writes are the slower path, taken only when renaming would lose something |
| B. Always in place for links (Vim) | the same | — | — | a failed write breaks the shared file the link points to; A writes the target safely |
| C. Ignore metadata | fewest syscalls | — | — | ACLs, tags and groups silently lost on every save |
| D. `ReplaceFileW` on Windows now | similar | another code path to test without a Windows machine here | — | its failure modes are untested; left for a founder-reported need |
| E. Copy macOS ACLs with `acl_get_file`/`acl_set_file` | similar | needs the C ACL API from Rust, untestable here | — | Apple SDK can't be used on Linux; left as a limitation |

## Tests
`crates/ide-write/tests/faults.rs`:
- links: absolute, relative, two hops, dangling, a loop;
- hard links: written in place, and rescued by a rename when the in-place write fails;
- group and mode kept;
- new scripts executable;
- a folder refused;
- `user.*` attributes kept, and an ACL when `setfacl` is available (it isn't on this host,
  so the test says so and checks the group only).

`crates/ide-doc/tests/save_safety.rs` repeats the link, hard link, mode and attribute cases
through `Document::save`.
