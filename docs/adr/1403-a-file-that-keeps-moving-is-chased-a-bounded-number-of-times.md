# 1403 — A file that keeps moving while it is saved is chased a bounded number of times

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AM, under spec §13.0 · **Tickets:** hardening AM (independent review of batch AK, finding 6) · **Amends:** ADR 1380 (decision 5) · **Related:** ADRs 1073, 1333, 1361, 1402

## Context
ADR 1380 makes a save that ends after its file moved again where the file is now. Ctrl+S
(`run_save`) chases each further move (every `Finished::Moved` starts another save), but the
two blocking callers did not:

- the settle at a quit or a system end (`settle_saves_blocking`) ran the job and its
  follow-up once each (`for _ in 0..2`) and dropped a third `Finished::Moved`: a stray with
  the saved text at the second name, the old text at the third, the document dirty. No loss
  (the snapshot keeps the text at a system end, the quit asks), but an extra file.
- `Document::save` ran one follow-up and dropped a second `Finished::Moved` with `let _`,
  returning `Ok`.

On main neither could see a second move: nothing could move a document inside
`Document::save`'s `&mut self`, and the settle's loop applies no watcher batch between its
runs, so its follow-up met a later move only as ADR 1380's order c, recorded as saved with a
stray. ADR 1402 now lets a save see a move inside its write, which makes both reachable.
**Verdict: plausible on main (not reachable through the API), confirmed with ADR 1402;
fixed with it.**

## Decision
1. `ide_doc::MOVES_CHASED` (8) bounds every chase: `Document::save` and the settle follow a
   file that keeps moving up to 8 times, each time where it is now (a move seen by the save,
   ADR 1402, or a rename the watcher reported, ADR 1252).
2. Past the bound, the save is not recorded: `Document::save` returns an error ("the file
   kept moving while it was saved"), the settle logs it ("left unsaved after 8 moves");
   the document stays dirty, every file is left where it is, and at a system end the
   snapshot already holds the text (ADR 1333).
3. Ctrl+S keeps chasing as before (each step is its own save in flight, waited for at a
   quit).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One bound for every chase, then an honest failure (chosen)** | At most 8 saves for a file that never stops moving | One constant | — | — |
| B. Chase without a bound | A file moved in a loop by a tool keeps a quit waiting forever | — | — | A hung quit |
| C. Keep one follow-up and report the rest | — | Leaves the extra file the review found | — | — |

## Tests
- `ide-doc` `tests/strays.rs::a_file_that_moves_twice_during_a_save_is_chased` (main: the
  document stayed at `a.ex`; now at `c.ex` with the saved text, no stray left) and
  `a_file_that_keeps_moving_is_chased_a_bounded_number_of_times` (9 moves: an error after
  8, the document dirty, nothing removed).
- The settle's loop has no unit harness (no GPUI test context for `Editors`); it is the same
  rule over the same calls, and crash cases `sigterm-mid-save` and `rename-mid-save` run
  it.
