# 1383 — The crash cases' slow save is held inside its write, with the save lock taken

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AK, under spec §13.0 · **Tickets:** hardening AK (independent review of batch AI, finding 3) · **Amends:** ADR 1365 (decision 4) · **Related:** ADRs 1070, 1073, 1361, 1380

## Context
`IRIDIS_JOURNEY_SLOW_SAVE_MS` (driver builds only, ADR 1365) was meant to put a save in
flight that a system end has to wait for (ADR 1361). It slept on the save's background
thread **before** `SaveJob::run`, that is before the save took its document's save lock
(ADR 1073). At the end, `settle_saves_blocking` ran the job again on the UI thread, found
the lock free and wrote the file itself at once; the held thread then woke up to an
already written version. Crash case `sigterm-mid-save` therefore never had the end wait for
a save mid-write: its `SIGTERM`-to-exit was 0.20 s on main (e655727), the same as with no
save at all, and a settle that hung on a save could not be seen by any case.

Verified on main's driver build with this batch's crash case: `sigterm-mid-save` failed with
"the save was never held inside its write (no held-save log line); the end settled no save
in flight; the held save never finished its write", `SIGTERM` to exit 0.20 s. **Verdict:
confirmed.**

## Decision
1. **The hook holds the save inside the write**: `journey::slow_save(path)` installs an
   `ide-write` fault hook (`Fault::BeforeRename`) for the save's resolved path. It runs after
   the conflict check, with the temporary file complete and synced, just before the rename,
   while `SaveJob::run` holds the document's save lock. Every save of that path is held; each
   hold logs "journey: a save is held N ms inside its write" and "journey: the held save
   goes on".
2. **Driver builds only**: ide-ui's `driver` feature now enables `ide-write/fault-inject`.
   It adds only a path lookup per write, no download (`libc`, already in the tree); demo and
   release builds never enable `driver`. ide-write's manifest says so.
3. **`settle_saves_blocking` logs how long it waited** ("saves in flight: N settled in M
   ms"), so the case can tell a settle that waited from one that did not.
4. **`sigterm-mid-save`** holds the save 2.5 s, waits for the held line, types, sends
   `SIGTERM`, and requires the settle to have waited about what was left of the hold (at
   least that minus 0.4 s), the held write to have finished, the exit within the budget,
   the saved text on disk, no temporary file, and no false "changed on disk" at the next
   start.
5. **`rename-mid-save`** (ADR 1380) uses the same hook (7 s) to rename the file while its
   save is inside the write.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `ide-write`'s existing before-rename hook, keyed by path (chosen)** | A lookup per write in driver builds; nothing in demo or release builds | Reuses the hook the save-safety tests use; holds exactly mid-write | — | Every write of that path in the driven run is held (the cases want that) |
| B. A hook inside `SaveJob::run` in ide-doc | Same | A test feature in a core crate that has none | — | — |
| C. Sleep after `run` returns (the result held) | — | The write is done; the settle finds it written and waits for nothing | — | Same flaw as before |
| D. Keep the hook, check only the outcome | — | The case cannot fail for a settle that never waits | — | Finding 3 stays |

## Tests
- Crash case `sigterm-mid-save` (main: "never held inside its write … settled no save",
  0.20 s; now the settle waits for the save mid-write, exit 0, the newer text offered with
  no warning). Measured figures are in `docs/progress.md` (hardening AK).
- Crash case `rename-mid-save` (ADR 1380).
