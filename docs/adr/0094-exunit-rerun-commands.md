# 0094 — Exact rerun commands (TE-04) and "rerun all failed"

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11, under spec §13.0 (lead agent reviews) · **Tickets:** A-11 (consumed by D-02, D-03)

## Context
TE-04: **Rerun test (same seed)** reproduces the test's seeded randomness, not suite
ordering; **Rerun original selection (same seed)** reproduces the original ordering; plus
**rerun all failed**. Spec §8.7: preserve the seed and relevant flags; test paths relative
to the correct umbrella app. W2 shows the exact command and "Copy reproduction".

## Research
- `mix test` (1.19/1.20) location handling: when paths are given, Mix applies
  `ExUnit.Filters.parse_paths/1`'s `[exclude: [:test], include: [location: …]]` with
  `Keyword.merge`, which **replaces** every `--include`, `--exclude`, `--only` and the
  helper's excludes. Verified: `mix test a_test.exs:10 b_test.exs --only test:x` prints
  `Including tags: [location: …]` only. Without locations, `--include X` next to `--only`
  widens the selection (filters are ORed): `--only test:x --include iridis_failing` ran the
  failing tests too.
- `--only test:<name>` compares `to_string(test.name)`; ExUnit names are unique per module.
  Tests generated in a comprehension share a file and line, so `file:line` selects all of
  them.
- ExUnit seeds `:rand` per test from the suite seed, module and test name; ordering is
  shuffled from the seed over the selected modules. Verified: the fixture's
  `test seeded randomness` prints the same value when rerun alone with the seed; rerunning
  the selection with the seed reproduces each module's test order (all four cells).
- Mix's `--failed` reads `.mix_test_failures` in `_build`, rewritten by every `mix test`
  (including the user's terminal runs). `--stale` depends on the stale manifest, which the
  run itself updates.
- Windows command lines are limited to 32,767 characters.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Rerun test: from the suite's app dir, `file:line --seed N` (+ original configuration flags minus filters); `file --only test:<name>` when the line is shared. Selection: original args with `--seed N`; `--failed`/`--stale` replaced by what the run selected. All failed: explicit locations (shared lines as locations, with a note), one command from the app dir or the umbrella root (`apps/<app>/…`), `--failed` only above 400 locations (with a note)** | Each rerun runs exactly the intended tests | The command shown is the command that takes effect (dropped filters would be ignored by Mix anyway); copyable; works from a terminal | One command per action; notes explain any imprecision | Shared-line siblings rerun in "all failed" when mixed with other locations |
| Rerun all failed with `mix test --failed` | Mix does the bookkeeping | Short command | — | Reruns whatever the *last* `mix test` in that project failed, which need not be the run on screen |
| Rerun test by `--only test:<name>` always | — | One form | Long commands | Duplicate names across modules select several tests when files are given |
| Keep every original flag in single-test reruns | — | — | — | Shows `--include` flags Mix ignores, or widens `--only` selections |

## Decision
`TestRun::rerun_test`, `rerun_selection`, `rerun_failed` return `RerunCommand { kind,
request: RunRequest { cwd, args }, seed, note }`; `display()` gives the copyable
`mix test …` (POSIX quoting; double quotes on Windows); the IDE runs them with
`MIX_ENV=test`. Configuration flags carried into single and failed reruns: every switch
except selections (`--only`, `-n/--name-pattern`, `--failed`, `--stale`, `--partitions`,
`--repeat-until-failure`, `--seed`) and filters (`--include`, `--exclude`). The UI shows
`RERUN_CAVEAT` next to both actions.

Example (umbrella fixture, failing run with seed 88286 from the root):

```text
Rerun test:          (apps/ledger) mix test test/ledger/failing_test.exs:34 --seed 88286
Rerun test (shared): (apps/notify) mix test test/notify/generated_test.exs --only 'test:test generated 2' --seed 88286
Rerun selection:     (root)        mix test --include iridis_failing --seed 88286
Rerun all failed:    (root)        mix test apps/ledger/test/ledger/invalid_test.exs:15 … apps/notify/test/notify/failing_test.exs:14 --seed 88286
```

## Reasoning
Exactness is the developer-experience requirement here (G5: "correct test, seed and
command"); explicit locations are exact and independent of Mix's manifests, and they cost
nothing extra to run. Dropping filters Mix would ignore keeps the displayed command honest.

## Consequences
- D-02 runs a `RerunCommand` by passing its `request` to `ExUnitRunner::start`.
- A canceled or blocked rerun keeps the prior failure (TE-03) is the UI's job: the model of
  the original run is unchanged by a rerun.

## How to overrule
Switch "rerun all failed" to `--failed` by replacing the explicit-location branch with the
existing fallback; keep the note so the UI says which failures will run.
