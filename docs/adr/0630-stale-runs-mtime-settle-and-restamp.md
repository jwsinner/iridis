# 0630 — Stale runs: a follow-up waits 1.1 s after the previous run, and ambiguous saves are re-stamped

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for Q-02, under spec §13.0 · **Tickets:** Q-02 · **Related:** ADRs 0255, 0004

## Context
The gated test `phase_d::stale_run_after_editing_one_module` failed about half the time
in the full ide-exunit gated suite and passed alone. Its second `mix test --stale`, after
an edit to `SampleBank.Notifier`, sometimes ran no tests at all.

## Research
- **Mix's rule** (Elixir 1.20.5, `Mix.Compilers.Test` and `Mix.Utils`):
  - `set_up_stale/3` takes `modified = Mix.Utils.last_modified(manifest)`. That is the
    mtime of `_build/test/lib/<app>/.mix/compile.test_stale`, in **whole posix seconds**
    (`:elixir_utils.read_posix_mtime_and_size`).
  - A test file is stale when its mtime is `> modified`.
  - A module counts as changed when its `.beam` is `stale?` against the manifest. That is
    also a strict `>` on whole seconds (`stale_stream/2`).
  - A run that selects nothing still writes the manifest. The missed change is then
    recorded as seen, so it is **lost**, not just delayed.
  - Compilation itself is not affected: `Mix.Compilers.Elixir` compares the stored mtime
    with `!=` and also checks size and digest.
- **Reproduced without Iridis.** In a copy of `fixtures/library`, six rounds of `mix
  test --stale`, an edit to `notifier.ex`, then `mix test --stale` again. Every round
  where the beam's second equalled the manifest's second printed "No stale tests". The
  other rounds ran StatementTest's 2 tests.
  ```
  manifest=1797686595 beam=1797686595 same_second=yes -> No stale tests
  manifest=1797686595 beam=1797686596 same_second=no -> Result: 2 passed
  manifest=1797686598 beam=1797686598 same_second=yes -> No stale tests
  ```
- **Why "about half".** The test saves right after the first run ends. The second run
  starts after the 150 ms debounce, and its compile follows about 0.3–0.6 s later. Whether
  that lands in the same wall-clock second as the manifest write is close to a coin toss.
  Alone, the first run includes the first compile, so its timing differs.
- **This is a product bug, not only a test bug.** A user who saves twice in quick
  succession with "stale tests on save" on gets the same miss, and the IDE never runs the
  tests of the second edit. A **test file** saved in that second is missed the same way.
  Delaying the run does not help there, because the file's mtime is its save time.
- **Clocks.** Linux stamps files from the coarse clock (`ktime_get_coarse_real_ts64`,
  up to a jiffy, 1–10 ms, behind). Windows stamps them from a ~15.6 ms tick. APFS and NTFS
  keep sub-second mtimes, but Mix reads seconds on every OS.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Settle + re-stamp in the scheduler**: a follow-up starts ≥ 1.1 s after the previous stale run ended; files saved during a run or within 1.1 s after it get mtime = now (content untouched) just before the follow-up's `mix test` | Adds up to 1.1 s **only** to a follow-up that comes within 1.1 s of the previous run; first runs and later saves are unchanged. Re-stamping: one open + `futimens` per file, on the run's driver thread | No edit is lost, for lib and test files | — | Touches the mtime of a file the IDE just saved. Saving checks content hashes when mtimes differ (`ide_fs::stamp`), so it causes no false conflict |
| B. Fix only the test (set the edited file's mtime explicitly, as the ticket suggested) | — | The product keeps losing quick follow-up edits | — | Hides a real bug |
| C. Rewind Mix's manifest mtime by 1 s after each stale run | Free | Over-selects tests changed in the previous second (harmless) | — | Writes into Mix's private `_build/.../.mix` files at a path that depends on Mix internals and the build path |
| D. Wait for a second boundary by wall clock (`SystemTime`) instead of a fixed 1.1 s | Shorter wait on average (~0.5 s) | Same | — | The file-system clock and `SystemTime` are different clocks (coarse vs fine), and the boundary math needs a margin anyway. It does not cover test files |

## Decision
**A.**
- `ide_exunit::MTIME_SETTLE = 1100 ms`: one second plus a margin for coarse
  file-system clocks.
- `StaleScheduler` remembers when the last stale run finished. `poll` and
  `next_deadline` return the later of the debounce and `finished + MTIME_SETTLE`.
- A relevant save while a run is active, or inside the settle, goes on a re-stamp list.
  The list is deduplicated and capped at 256 files.
- `take_restamp()` hands the list to the run (`RunOptions::restamp`). The runner sets each
  file's mtime to now after the trust check and before spawning `mix test`, on the job's
  driver thread, never the UI thread. A file that is gone or read-only is skipped.
- Untrusted folders run nothing: the list is cleared with the pending save.
- **Not covered: FAT and exFAT volumes** (2 s mtime resolution). A follow-up within 2 s
  can still be missed there. They are rare for source trees.
- **Measured:** the gated test now also edits a test file right after the second run
  ends and expects only that module to run. 20 consecutive full gated runs pass
  (`docs/progress.md`, Q-02).
