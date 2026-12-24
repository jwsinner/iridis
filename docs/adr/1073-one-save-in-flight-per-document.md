# 1073 — One save in flight per document; older saves never land last

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (VSC-01, JB-02) · **Related:** ADRs 0121, 1070, 1072, 1074

## Context
Saves run off the UI thread as `SaveJob`s: an O(1) copy of the rope, the path and the
expected stamp. On main:

- every job of one process for one file used the temporary name `.<name>.iridis-save-<pid>`.
  Two jobs truncated and wrote the same inode. The loser's rename failed with `ENOENT`, and
  the in-place fallback wrote *its* rope, often the older one. The probe: 300 of 300 runs
  ended with the older text on disk.
- `Editors::save` started a job whether or not one was running. Ctrl+S twice on a large
  file, format-on-save followed by a manual save, `:w` followed by Run Test (whose
  `save_all_now` saved synchronously) all raced.
- the second save's conflict check saw the first save's write as "someone else changed the
  file".
- `finish_save` accepted whichever finished last, so an older save finishing after a newer
  one put the older stamp, and the older clean version, back.

## Research
- **VS Code** keeps one save per resource in flight (a sequencer in its text file model),
  queues the next, and joins a save of an unchanged version with the running one.
- **IntelliJ** saves on the UI thread under a write lock, so saves are naturally serial
  (at the cost of the stall ADR 1074 avoids).
- **Vim** saves synchronously.

## Decision
- **A per-document gate in `ide-doc`.** Every `SaveJob` of a document carries the same
  `Arc<SaveGate>` (a mutex holding the last finished save). `SaveJob::run` takes the gate,
  so two jobs of one document never write at once, whatever thread or caller runs them:
  - **Superseded:** if a newer version has finished meanwhile, the older job writes nothing
    and returns the newer result.
  - **Already done:** if the same version has finished, the disk still matches it and the
    save isn't forced, the job returns the earlier result and writes nothing.
  - **Own write:** the conflict check accepts the disk as it was after this document's last
    write, as well as the stamp the job was made with.
- **`finish_save` ignores an older version** for the same path (`finished`), so the newest
  result wins whatever the order of completion.
- **Coalescing in the GUI.** `Editors::save` keeps at most one save per document in flight:
  a Ctrl+S during a save is recorded (`save_again`) and runs once, with the latest text, when
  the save ends. Five presses during a slow save make one more write, not five.
- **Synchronous waits.**
  - Close and quit run `settle_saves_blocking`: each in-flight job is run again on the
    closing thread, which waits on the gate and returns at once if the job is done. Ctrl+S,
    then quit, can't quit before the file is written, and doesn't ask about unsaved changes.
  - A run after `:w` waits too (ADR 1074).
- **Unique temporary names** (ADR 1070) make a second writer in another process safe as
  well.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Gate per document in `ide-doc`, coalescing in the GUI** | saves of different files still run in parallel; repeated Ctrl+S writes once more, not n times | the rule lives with the job, so every caller gets it | the tab's dot clears once, at the newest save | a hung disk holds the document's later saves (as it would anyway) |
| B. Coalescing in the GUI only | the same | callers outside `Editors` (Save All, run-before-save) race again | — | Save All and Run Test bypassed it on main |
| C. One global save thread | serial across files: a slow network file delays every other save | simple | — | one stuck file blocks all saves |
| D. Cancel the older save | the same as A | cancelling a write half-way is what loses data | — | — |

## Tests
`crates/ide-doc/tests/save_safety.rs`:
- `sequential_saves_captured_before_either_ran_do_not_conflict` (main: a conflict with its
  own write);
- `an_older_save_that_ends_last_does_not_overwrite_a_newer_one` (main: the same);
- `concurrent_saves_of_one_document_stress`: 300 rounds of two threads saving different
  sizes. Main had 596 bad results (the disk with the older text, a stamp out of step with
  the disk); the branch has none.
- `a_save_waits_for_the_one_in_flight`: a hook holds save A before its rename; save B must
  not finish within 200 ms, and the disk keeps the old text until A lands.
- `running_a_finished_save_again_writes_nothing`: the same inode, then a conflict after an
  external change.

GUI: the journey `save-then-quit` (Ctrl+S on a symlinked file, then quit at once).
