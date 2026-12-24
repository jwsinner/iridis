# 1181 — A held recovery snapshot is never replaced: each text gets its own name, and the newest of a file is offered first

**Status:** accepted; amended by ADR 1203 (without hard links the snapshot is copied into a new file, never renamed)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 2) · **Related:** ADRs 0123, 0152, 1075, 1115

## Context
At start, triage moves each snapshot of a dead session into the shared `<data>/recovery/held/`
under its own name, `<key>.snap`, where `key` is a hash of the file's path (ADR 1075). When a
held snapshot of the same file was already there, the move *deleted* it first ("the newer
one supersedes it"). That loses text in two ordinary cases:

- **A.** Two windows die with the same file dirty (a crash of the desktop session, a power
  cut). Each folder holds its own text of that file; only the second one moved survives.
- **B.** The user chose Decide Later, opened the file again, typed, and that session died
  too. The text they chose to keep was deleted, unasked.

## Research
- **Vim** keeps one swap file per buffer and names the next `.swo`, `.swn`, …, when one
  exists; it never overwrites a swap file and lists each one when asked to recover.
- **VS Code** backups are per window (a folder per workspace hash), so two windows never
  share a name; a restore offers each window's backups.
- **Emacs** auto-save files are per buffer name (`#name#`) and are overwritten by the next
  session's auto-save, the loss this ADR avoids.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Never replace: same text is a duplicate (deleted), other text gets the next free name `<key>-<n>.snap`; the dialog offers each file's newest and says how many older versions are kept** | One read of a held file per name clash, at start only | A few lines in `recovery.rs` | One row per file, as before, with a note | The older versions come back at each start until restored or discarded, which is what "kept" means |
| B. Unique names, every version a row | The same | The dialog's Restore would apply two texts to one tab in turn | Rows that look the same | Restore of all rows means the last one wins: the order matters |
| C. Keep the newest only (main) | — | — | — | Loses text in A and B |
| D. Merge versions | — | No base text to merge from | — | Wrong merges |

## Decision
**A.**
- `recovery::hold` moves a snapshot into `held/` with a hard link (which fails if the name is
  taken) and an unlink, or a checked rename where links are not supported, so two triages at
  the same moment cannot replace each other's either.
- A held snapshot with the same path and text: the incoming one is a duplicate and is
  deleted. Any other: kept, and the incoming one takes the next free `-<n>` name.
- `offers()` groups by file. Each file's newest snapshot (by the snapshot file's time) is
  offered. `Offer::older` counts the rest, and the row reads "· 1 older version kept for
  later". Restore or Discard act on the one shown; the next start, or **Restore Unsaved
  Changes…**, offers the next.

## Tests
`crates/ide-ui/src/recovery.rs::held_snapshots_of_one_file_are_all_kept` covers A, B, a
duplicate kept once, and the next version offered after a discard. It failed on main:
"a held text was deleted", left `["# first window\n"]`, right
`["# first window\n", "# second window\n"]`.
