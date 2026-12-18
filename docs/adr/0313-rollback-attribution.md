# 0313 — Rollback: a file is restorable only while it is exactly what this operation left

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-08/C-13, under spec §13.0 · **Tickets:** C-13 (G15)

## Context
W12 step 8: "It offers to restore each file only if the file hasn't been changed by anything
except this operation since the snapshot; otherwise it shows the diff and leaves the file
alone." G15: "rollback follows W12 step 8; no silent file rewrite". The case that matters:
the user edits `mix.exs` in another editor (or a terminal `git checkout` rewrites
`mix.lock`) while the fetch runs. The IDE must never overwrite that newer edit. The
operation writes `mix.exs` itself (the plan); Mix writes `mix.lock`.

## Research
- **Content, not time.** mtimes have coarse resolution on some filesystems and are kept by
  `cp -p`/`git` in ways that don't mean "unchanged"; ide-doc and ide-search already use
  `(len, xxh3)` stamps for conflict checks (ADR 0162). The same stamp here.
- **`mix.exs`.** Only the operation's edit is ours, and its exact bytes are known (the
  `apply_to_disk` stamp, or the editor's save stamp).
- **`mix.lock`.** Mix's bytes are not known in advance. What can be known: the lock Mix
  started from (the queue's start hook, ADR 0312), the lock when the job ended, and whether
  Mix waited for another Mix (`Record::mix_lock_wait`: a terminal `mix deps.get` held the
  deps directory). Mix rewrites the lock from its own resolution when it writes, so an
  editor's write *during* Mix's run is overwritten by Mix itself if Mix writes after it —
  no attribution can save that edit, and none is attempted.
- **Time of check.** The offer may stay on screen for minutes. The decision must be re-made
  when the user clicks.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Stamp rules: `Unchanged` if the file equals the snapshot; `Restorable` if it equals what this operation left (mix.exs: the edit's stamp; mix.lock: the end-of-job stamp, only if Mix started from the snapshot and waited for no other Mix); otherwise `Conflict { snapshot, current }`. Re-checked inside `restore`, then an atomic write (or removal if the file did not exist)** | Two reads per check | One rule per file, unit-tested without Mix | The conflict carries both texts for the diff view | A change made while Mix runs and then matched byte-for-byte by Mix's own write is indistinguishable (it is Mix's content) |
| B. Watch both files during the fetch, any event not from Mix → conflict | Watcher plumbing per fetch | Can't tell Mix's write events from others either | — | Same blind spot, more code |
| C. Always restore on failure | — | Simple | — | Clobbers the user's newer edit: violates W12 |
| D. Never offer restore of `mix.lock` | — | — | Leaves a half-updated lock after a cancel | — |

## Decision
Option A. `Rollback::refresh` re-evaluates when the watcher reports a change while the offer
is shown; `Rollback::restore` re-checks and refuses with the current state
(`RestoreError::NotRestorable`). A file the snapshot did not have is removed on restore.
New `deps/<name>` (including Hex's `.<app>.hex-staging`) and `_build/<env>/lib/<app>`
entries are listed in `new_deps`/`new_build` and never removed.

## Reasoning
1. **Performance.** Stamps cost two small reads; no watcher subscription per fetch.
2. **Developer experience.** The rule is the spec sentence made exact; every state is a value
   the GUI renders.
3. **UI polish.** The user sees "Restore" only when it is safe, and otherwise a diff of
   their newer version against the snapshot.

## Consequences
- Tested: external `mix.exs` edit during a stalled fetch → `Conflict`, restore refused, file
  untouched; lock rewritten while the fetch is queued → `Conflict`; restore after an edit
  made between offer and click → refused (`crates/ide-hex/tests/fetch.rs`, unit tests in
  `fetch.rs`).
- Remaining window: between the re-check and the rename inside `restore` (microseconds).

## How to overrule
Treat every `mix.lock` change during the job as Mix's: drop the start-stamp and
`mix_lock_wait` conditions in `FetchJob::finish`. Offer nothing for the lock: classify it
`Conflict` unconditionally.
