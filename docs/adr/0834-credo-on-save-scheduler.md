# 0834 — Credo on save: 300 ms debounce, coalesced, deferred during test runs and cancelled for them

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0255, 0831

## Context
Credo should run on save of changed files. A save-triggered run must never queue behind or
delay a test run the user started, and must add nothing to the UI thread's save path. Saves
come in bursts: Save All, format on save, "save before run".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. One run per save | a VM per file in a Save All | results per file, fast for one file | — | many short jobs in the dev lane |
| B. Stale tests' shape (ADR 0255): debounce, coalesce the files saved in the window or during a run, defer while a test run is queued or running, cancel a save run when a test run is requested and check its files again afterwards | one run per burst; no CPU taken from a test run | the files the user saved, checked about a third of a second after the burst | — | a test run postpones the check |
| C. Always the whole project | 1.4 s and more on big projects | issues of files the user did not touch appear on save | — | — |

## Decision
B, as the pure state machine `ide_mix::lint::schedule::SaveScheduler` with the clock passed in:

- **Relevant saves:** `.ex` and `.exs` files under the project root, outside `deps/`,
  `_build/` and hidden directories. Saves in an untrusted folder are dropped, not replayed.
- **Debounce:** 300 ms after the last save (Credo costs a VM boot of about 0.5 s; bursts are
  common). More than 64 files at once check the project instead.
- **Tests first:**
  - While a test run is queued or running, a due run waits (polled every 500 ms).
  - A test run requested while a save run is active cancels it. Its files are checked again
    once it ends.
  - Credo's dev build root is separate from the test lane anyway.
- **On the UI thread:** the save handler does one set insert and arms one timer.
- **Off switch:** `credo.on_save` (Toggle Credo on Save). A user "Run Credo" covers the
  pending saves.
- **Clearing:** a file-scoped result replaces Credo's set for exactly those files, so
  fixing the issue and saving clears it (the acceptance test does this on the fixture).

## Measurements
Saved-file run on `lint_demo`: 0.54 s (Elixir 1.19.7) and 1.36 s (Elixir 1.20.5 on a loaded
machine), from submit to parsed result. The first run after `deps.get` also compiles Credo
(3.6 s).
