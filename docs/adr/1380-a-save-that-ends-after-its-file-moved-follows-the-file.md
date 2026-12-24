# 1380 — A save that ends after its file moved follows the file

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AK, under spec §13.0 · **Tickets:** hardening AK (independent review of batch AI, finding 1) · **Amends:** ADRs 1073, 1360 · **Related:** ADRs 0544, 1070, 1252, 1282, 1361, 1382, 1383

## Context
`Document::finish_save` took the save's path whenever it differed from the document's:
meant for Save As, it also fired when the file had moved between the save's capture and its
result (a module rename, Rename… in Files, `git mv` seen by the watcher; ADR 1360's
`set_path`). The document went back to the old path while the tab showed the new one; the
recovery snapshot named the old path again (so after a crash the next start offered text
for a "deleted" file and Restore made it again), and the next save wrote the old path.

A move can land at three points of a save (`SaveJob::run`, ADRs 1070 and 1073):

| When the move lands | What the save did | Left on disk |
|---|---|---|
| a. after the write (before its result reaches the UI thread) | wrote `a.ex`; the rename took the bytes to `b.ex` | `b.ex` with the saved text |
| b. before the job ran | the conflict check found `a.ex` gone: `Conflict { current: None }` | `b.ex` with the old text; the UI asked "a.ex was deleted on disk" about a file the tab no longer names |
| c. between the conflict check and the safe writer's rename | the rename made `a.ex` again | `b.ex` with the old text **and a stray `a.ex`** with the saved text |

(c) is a window of one `fsync`; on a slow disk or network share it is long. (b) also follows
a save waiting behind another one of the same document.

Verified on main (e655727): `ide-doc` `tests/recovery.rs::a_save_finished_after_its_file_moved_keeps_the_new_path`
(order a) failed with "doc path after finish_save: Some(…/a.ex)"; `tests/save_safety.rs::a_save_written_after_its_file_moved_leaves_no_stray_file`
(order c, the move made by an `ide-write` hook just before the rename) failed with "doc
path after finish_save: …/a.ex", the stray `a.ex` left; crash case `rename-mid-save` on
main's driver build, and on main's with only this batch's test hook: see Tests. **Verdict:
confirmed** (older than batch AI).

## Decision
1. **Only a Save As moves the document.** `SaveJob` and `SaveDone` say whether they are a
   save as (`save_as_job`). `finish_save` of any other save whose path is not the
   document's records nothing and returns `Finished::Moved(job)`: the same save (its text,
   version and `force`) to where the file is now, to run off the UI thread and finish in its
   place. `finish_save` is `#[must_use]` so no caller can drop it.
2. **That job writes only if it has to.** If the file at the new path holds exactly what the
   save wrote (order a), nothing is written and the save is recorded with the file's stamp
   there (ADR 1382). Otherwise (order c) it writes the saved text to the new path, conflict
   checked as any save against the stamp the document had, then **removes the stray file at
   the old path**, only if it is still exactly what that save wrote (same length, hash and
   modification time) and the new path now holds the same bytes. A file someone made at the
   old path since is left alone. A stray that cannot be removed is logged
   (`SaveDone::stray_left`).
3. **A save that failed because the file moved first (order b)** is made again where the
   file is now (`Document::save_job_after_move`), without a question about the old name;
   only a failure there is reported, under the file's current name.
4. **A rename the watcher reported while the save ran is followed when the save ends,
   before the save is finished.** Files' Rename…, `git mv` and other programs reach the tab
   through the watcher, which puts a rename off while the tab's save is in flight (ADR 1252)
   and followed it at the next check. In order c that check found the old name again (our
   stray, exactly our stamp), took it as unchanged and dropped the rename: the tab stayed at
   the old name, and both files were left. Now the pending rename moves the tab first
   (`follow_rename_reported_during_save`), so the save's result arrives for a moved document
   and decisions 1–3 apply.
5. **Every caller follows it:** Ctrl+S (`run_save`, which also runs the follow-up: it is in
   flight for the quit and the system end, ADR 1073), Save All before a run, the settle at a
   quit or a system end (`settle_saves_blocking`, which runs the follow-up on the spot, once:
   a second move during it is not chased), and `Document::save`.
6. The text written is the text the user saved (the captured version), not text typed
   since: the document stays dirty if it changed meanwhile, as after any save.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Record nothing; the same save to the new path, writing only when the move did not take the bytes; remove our stray (chosen)** | One `stat` (and a hash only on coarse clocks) for the rare moved save; one extra write only in order c | One rule for all three orders; callers cannot forget it (`#[must_use]`) | No question about a file the tab no longer names; no stray file | The extra write happens after the move; a second move during it is not chased (logged) |
| B. Keep the current path, adopt the stamp, done | None | Wrong in order c (`b.ex` keeps the old text but is marked saved: the next start or a reload loses the save) and b | — | Silent loss of a save |
| C. Take the document's save lock in every move (Rename…, module rename, watcher) | A wait in the move on a slow save | Every mover must know about saves; the watcher's moves come from other programs and cannot | A move stalls behind a slow save | Misses `git mv` and other programs entirely |
| D. Rename the stray over the new path | One rename | Loses the new file's hard links and attributes (ADR 1070's reasons) | — | Replaces a file changed since without a check |

## Tests
- `ide-doc` `tests/recovery.rs::a_save_finished_after_its_file_moved_keeps_the_new_path`
  (order a; main: the document went back to `a.ex`; now `Finished::Moved`, the follow-up
  writes nothing (the file's time is unchanged), the document is clean at `b.ex`, its
  snapshot names `b.ex` with no disk change, no `a.ex`).
- `tests/save_safety.rs::a_save_written_after_its_file_moved_leaves_no_stray_file` (order
  c; main: `a.ex` again and a stray; now `b.ex` holds the saved text and `a.ex` is gone),
  `a_save_that_ran_after_its_file_moved_is_made_where_the_file_is` (order b),
  `a_save_as_still_moves_the_document`, `a_file_made_at_the_old_path_since_is_not_removed`.
- Crash case `rename-mid-save`: Ctrl+S held 7 s inside its write (ADR 1383), Rename… while
  it is held (on disk 1.5 s after Ctrl+S), so the write lands at the old name (order c in
  the app). **Main** (its hook held the save before the lock, so the save ran after the
  move: order b): "the save asked a question or never ended (dirty true); the renamed file
  lacks the saved text; the next start offered unsaved text for a saved file". **Main with
  only this batch's hook** (order c): the tab stayed at `money.ex`, made again with the
  saved text, next to `money_renamed.ex` with the old text. **Now:** the tab is clean at
  the new name 7.0 s after the rename (the follow-up save is held too), the renamed file
  has the saved text, no file at the old name, no question, nothing offered at the next
  start.
