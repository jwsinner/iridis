# 1382 — A document's own last write is recognised at the path its file moved to

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AK, under spec §13.0 · **Tickets:** hardening AK (independent review of batch AI, finding 1) · **Amends:** ADR 1073 · **Related:** ADRs 1070, 1072, 1380

## Context
A document's save lock remembers its last write (`SaveGate`, ADR 1073): a save never takes
the document's own write for an external change, and a save of the version already written
writes nothing. It matched that write by path. After the file moved, the write is the same
file under another name, but the rule no longer applied: the follow-up of a save that ended
after a move (ADR 1380, order a) compared the moved file with the stamp from *before* the
save and reported "changed on disk" for Iridis's own bytes; a system end's settle re-ran the
old job, found the old path gone and dropped the save (ADR 1361's rewritten snapshot then
recorded the old stamp: a false "changed on disk since" at the next start).

## Decision
1. **For a save of the document's own file (not a save as), the last write counts as the
   document's when the file at the save's path holds exactly its bytes** (same length and
   hash; the time may differ on a coarse clock: ADR 1072's comparison), even if it was
   written under another path. It is then treated as at that path: the conflict check
   passes, and a save of that version (or an older one) writes nothing and returns the write
   restamped at the new path.
2. A save as never matches a write at another path (writing over another file is a
   conflict unless forced, as before).
3. The check is one `stat` (and a read only when the time cannot be trusted), only when the
   last write's path differs from the save's: a save that did not follow a move costs the
   same as before.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Match the last write by the bytes at the save's path (chosen)** | One `stat` after a move only | One rule for the follow-up, the settle and a later Ctrl+S | No false "changed on disk" | A file someone else rewrote with byte-identical text counts as ours, which is harmless (same bytes) |
| B. Move the remembered write's path in `set_path` | None | `set_path` must reach the gate; a move by another program before `set_path` is still missed | Same | Misses order a when the watcher is late |
| C. Give the follow-up the stamp to expect | None | A special case for one caller; the settle and Ctrl+S after a rename stay wrong | — | — |

## Tests
- `ide-doc` `tests/recovery.rs::a_save_finished_after_its_file_moved_keeps_the_new_path`:
  the follow-up writes nothing (the moved file's modification time is unchanged) and is
  clean, `check_disk` unchanged.
- `tests/save_safety.rs::a_save_as_still_moves_the_document`: a save as after an earlier save
  is not mistaken for it.
