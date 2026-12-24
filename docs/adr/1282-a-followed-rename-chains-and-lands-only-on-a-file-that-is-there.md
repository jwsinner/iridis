# 1282 — A followed rename follows a later rename of the new name, and lands only on a file that is there

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AA, under spec §13.0 · **Tickets:** hardening AA (review of batches X and Y, finding 2) · **Amends:** ADR 1252 · **Related:** ADRs 0143, 1240

## Context
ADR 1252 keeps a rename reported while a tab's disk read is in flight (`DiskRead::moved`)
and follows it once the read lands. An independent review found where that pending name
goes stale:

1. **Renamed again.** A read of `a.ex` is in flight; a batch renames `a → b` (`moved = b`);
   a later batch renames `b → c`. That batch does not touch `a.ex`, the tab's path, so the
   tab was not looked at and `moved` stayed `b`. The read landed, `a.ex` was gone, and the
   tab moved to `b.ex`, which no longer existed, without the "deleted on disk" mark. The
   next save wrote the user's text to a new `b.ex` while `c.ex` kept the other program's.
2. **A stale name overwrote a newer one.** A check dropped for a newer read, or put off by
   a save, wrote the rename it carried back over the pending one.
3. **A move left the pending name behind** (`move_tab`, a refactoring's retarget): a later
   check of the new path could follow the old name's rename.
4. **A "deleted" notice before the follow.** A read that started before the rename landed
   with the old name gone and no rename of its own: the tab said "a.ex was deleted on
   disk; saving recreates it", then the follow-up check moved it.

Iridis has no Save As: `move_tab` is the only place a tab's path changes.

## Decision
1. A watcher batch that renames a tab's pending name (`from == moved`) moves the pending
   name on (`moved = to`) and checks that tab, as if the batch touched it.
2. A check whose old name is gone looks, on its own thread, at whether the rename's new
   name is a file. The tab follows only onto a file that is there; otherwise it is marked
   deleted ("… was deleted on disk; saving recreates it"), as a deletion is.
3. A check that is dropped or put off keeps its rename only when no newer one is pending
   (`get_or_insert`).
4. `move_tab` clears the pending name.
5. A check that finds the old name gone while a newer rename is pending says nothing and
   asks for the next check, which follows that rename.

Within one batch the watcher pairs a rename only when the old name is gone and the new one
is there when the batch is cut (`watch.rs`, `flush`), so `a → b → c` inside one batch never
reads as two renames, and following renames within a batch is not needed. Following them
by the batch's order would be wrong: changes are sorted by path, not by time.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Follow a rename of the pending name, look before moving, clear on move (chosen)** | One `stat` on the check's thread when the old name is gone | The tab ends on the file's last name | No notice before the follow | — |
| B. Look before moving only | Same | The tab is marked deleted instead of following `c` | "Deleted" for a file that is there | Save recreates `a.ex`'s text under `a.ex` |
| C. Follow every rename in a batch by order | — | — | — | The batch is sorted by path: `b → c` then `a → b` would send the tab to the wrong file and a save would overwrite it |
| D. Find the file by content when its name is gone | A folder scan | — | — | Two copies confuse it (ADR 1252's C) |
| E. Leave it (ADR 1252) | — | A save writes a stray file, the user's text not where the file is | — | Two diverging copies |

## Tests
- Journey `rename-during-read`, a second part: with `account_moved.ex` open and clean,
  another program changes it and its reread is held; it is renamed to `account_b.ex`, then
  2 s later (a batch of its own) `account_b.ex` to `account_c.ex`; the gate opens. The tab
  follows `account_c.ex`, holds the other program's text, and a save writes
  `account_c.ex` and creates neither `account_b.ex` nor `account_moved.ex`. **Main:**
  failed, "the tab follows both renames: not reached within 60 s", the tab on
  `account_b.ex` (a name that no longer existed), "deleted on disk false".
- The first part (ADR 1252) still passes.
