# 1074 — Save All and the save before a run happen off the UI thread

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (JB-12, VSC-01) · **Related:** ADRs 0121, 1070, 1073

## Context
Before a Mix job or a test run (C-05 step 3), and for the palette's Save All, main called
`Editors::save_all_now`, which saved every dirty tab with `Document::save` *on the UI
thread*. Each save is a write, an `fsync` and a rename (now also a folder `fsync`, ADR 1070).
With several dirty files, or one large file on a slow disk, the window froze for the whole
loop. It also ignored a save already in flight from Ctrl+S, racing it (VSC-01).

## Research
- **VS Code** saves on its extension host and main process asynchronously. "Save All"
  before a task waits for the saves to finish before starting it (`task.saveBeforeRun`).
- **IntelliJ** saves documents under a write action on its UI thread (the EDT). IJPL-39652
  and IJPL-158762 (the catalogue's JB-12) are the IDE sitting at "Saving…" for seconds or
  minutes.
- **Vim** saves synchronously, but saves one file at a time on the user's command.

## Decision
- **`Editors::save_all(window, cx) -> Task<Vec<String>>`.** It makes a `SaveJob` for every
  dirty tab on the UI thread (an O(1) copy of the rope each). It runs them one after another
  on the background executor, then applies the results on the UI thread the way a single
  save does (tab state, Expert's `didSave`, the `Saved` event for stale tests). It returns the
  tabs that failed, with the reason.
- **The run waits for the files.** `with_saved` (the save prompt before runs) and the
  generators' Save All call `save_all_then`, which starts the job, test or generator only
  once every file is on disk. If any save fails, nothing runs: "Not run: could not save
  money.ex (the disk is full)".
- **A save already in flight** counts as unsaved for the run. With no dirty tab but a save
  in flight (`:w`, then a run key at once), the run waits for it through the same path. The
  per-document gate (ADR 1073) makes the second job of a document return when the first
  lands, without writing again.
- **Close and quit** still save on the closing thread (`save_all_blocking`, after
  `settle_saves_blocking`): the window is going away, and the process mustn't exit before
  the files are written.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Jobs on the background executor, the run started when they're done** | the UI thread only makes the jobs (measured below) | the same result path as Ctrl+S | the window keeps painting; the run starts a moment later | a stuck disk delays the run, not the window |
| B. Keep saving on the UI thread (main) | a frame stall per file, unbounded on slow disks | simplest | freezes | JB-12 |
| C. Save in parallel, one thread per file | faster with many files on fast disks | more threads; the order of `Saved` events varies | — | many `fsync`s at once on one disk gain nothing |
| D. Start the run without waiting | fastest start | — | — | the run reads old files: the bug the prompt exists to prevent |

## Measured
Release builds, a bench outside the workspace, on this host's disk. 20 dirty documents of
50 KB each:
- **main's `save_all_now`**, the saves in a row: the time the UI thread was blocked;
- **branch**, making the 20 jobs: what the UI thread does now. The writes, with the folder
  `fsync`, happen on a worker.

Two interleaved rounds at load 20 (the host shared with other builds), p50 / p95 over 20
rounds:

| | main: UI thread blocked | branch: UI thread | branch: on the worker |
|---|---|---|---|
| round 1 | 44.2 / 50.8 ms | 0.006 / 0.007 ms | 75.1 / 82.8 ms |
| round 2 | 65.9 / 77.9 ms | 0.006 / 0.010 ms | 107.4 / 237.6 ms |

On main that was 3–5 frames frozen at 60 Hz for 20 small files on a local disk; slow disks
scale it. The worker's total is longer, because each save now syncs its folder (ADR 1070).
The run starts once the worker is done.
