# 1203 — Without hard links, a recovery snapshot is held by copying it into a new file, never by a rename

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch S, under spec §13.0 · **Tickets:** hardening S (finding 4; review of batch Q) · **Amends:** ADR 1181

## Context
Triage moves a dead session's snapshot into `recovery/held/` without replacing one already
there (ADR 1181): a hard link to the new name (which fails if the name is taken), then an
unlink. Where hard links are not supported (FAT and exFAT data folders, some SMB shares), the
fallback was `if to.exists() { AlreadyExists } else { rename }`. A second Iridis triaging the
same folder can take the name between the check and the rename, and `rename` replaces: that
snapshot's text is gone.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Copy into a file opened with `create_new` (fails if the name exists), `fsync`, then unlink the original; a failed copy removes its own new file** | One read and one write of a snapshot (small), only on file systems without links | The same "fails if taken" contract as the link | — | For a moment both copies exist; a crash then leaves a duplicate, which the next triage recognises (same text) and deletes |
| B. `renameat2(RENAME_NOREPLACE)` | One syscall | Linux only, and FAT and SMB often refuse the flag | — | Needs a fallback anyway |
| C. Take a lock on `held/` for every move | — | A second lock protocol beside the instance locks | — | — |

## Decision
**A.** `place` keeps the hard link; any other link error goes to `copy_new`.

## Tests
`ide-ui` `recovery::tests::without_hard_links_a_held_snapshot_taken_meanwhile_is_not_replaced`:
test seams (a thread-local "no hard links" switch, and a hook run just before the final step)
make another triage write the held name at the worst moment. It failed on main's logic with
the seams added: "the other triage's snapshot was replaced", left "mine", right "theirs".
It also checks that a free name gets the text and the original is removed.

## How to overrule
Put the checked rename back in `place` (the race returns).
