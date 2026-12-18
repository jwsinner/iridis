# 0442 — After removal: predict the lock from the lock graph, run `mix deps.unlock --unused` in the dependency transaction, `deps.clean` only on request and only when nothing still needs it

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-15, under spec §13.0 · **Tickets:** C-15

## Context
After the `mix.exs` edit (ADR 0440), the lock still lists the removed dependency and its
own dependencies. C-15 asks for four things:
- say beforehand when another dependency still needs it, so it stays in `mix.lock`;
- clean the lock through the C-05 queue inside C-13's `DepTransaction`, with the lock diff
  shown;
- offer Restore on failure with C-13's conflict rules (ADR 0313);
- leave `deps/<name>` unless the user asks for `mix deps.clean <name>`.

## Research
- **Mix (1.20.5).**
  - `mix deps.unlock --unused` drops every lock entry that the current dependency tree no
    longer reaches. It needs no network and no compilation (8.0 s measured under load in
    the gated test, 0.4 s in the GUI on `fixtures/phoenix`).
  - `mix deps.unlock <name>` drops that entry even when another dependency still needs it.
    The lock is then incomplete until the next `deps.get`.
  - `mix deps.get` leaves unused entries in place.
  - `mix deps.clean <name>` deletes `deps/<name>` and its `_build` output and leaves the
    lock alone.
- **Which entries go.** `mix.lock` records each package's dependencies with an `optional`
  flag (`ide_hex::lock::MixLock`). Mix resolves optional dependencies only when something
  else declares them. So the entries that stay are those reachable from the remaining
  declared dependencies (every `mix.exs` of the project) over non-optional edges. The rest
  leave.
- **Checked against Mix.** The gated test (`c15_remove_unlocks_unused_and_keeps_what_others_need`)
  uses a local Hex repository:
  - `iridis_fake_b` depends on jason, so removing jason leaves the lock byte-identical, as
    predicted;
  - removing plug drops exactly the predicted entries;
  - `deps.get --check-locked` passes afterwards.
  - On `fixtures/phoenix`, removing tailwind dropped `tailwind 0.5.2` and lazy_html was
    predicted to drop four entries.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. No Mix step: edit `mix.lock` ourselves | No BEAM | We would own Mix's lock format and its rules | Instant | Writes a file only Mix should write; breaks the "Mix is the authority" rule of C-13 |
| B. `mix deps.unlock <name>` | Same as C | One flag | Wrong lock when another dependency still needs it | Needs a `deps.get` to repair |
| **C. `mix deps.unlock --unused` as the transaction's job; the prediction from the lock graph shown before** | One short Mix run through the queue; the prediction is 0.1 ms (`ProjectDeps::removal_effect`) | Reuses `DepTransaction::fetch` with a different `MixCommand` (`unlock_command`) | Before: "esbuild still depends on jason, so it stays in mix.lock and deps/"; after: the lock diff | Also cleans entries an earlier removal left behind |
| D. `mix deps.get` after the edit | Network check, slower | Same plumbing | Leaves stale entries | Doesn't satisfy the lock-cleanup step |

## Decision
Option C:
- `ProjectDeps::removal_effect(target, name) -> RemovalEffect` returns:
  - `declared_elsewhere`: other `mix.exs` files that still declare it;
  - `required_by`: remaining dependencies that reach it over non-optional edges;
  - `leaves_lock`: the entries expected to go.
- The remove view shows these under MIX.LOCK, and the warning colour when `required_by`
  is not empty.
- **Apply** works as for adding (ADR 0402): `DepTransaction::begin` snapshots `mix.exs`
  and `mix.lock`, then the edit, then `fetch` with `mix deps.unlock --unused` in the
  project root as a user job (`JobKind::Task("deps.unlock")`) through the C-05 queue.
  - The fetch panel (`FetchKind::Remove`) shows the command, its output, "Dependency
    removed" and the lock diff ("mix.lock is unchanged: another declared dependency still
    needs it" when nothing changed).
  - On failure or cancel it offers **Restore (put the dependency back)**, under ADR 0313's
    rules: each file is restored only while it is exactly what the operation left, and
    otherwise the diff is shown.
- **`deps.clean`.** The checkbox "Also delete deps/<app> (mix deps.clean <app>)" is
  offered only when `deps/<app>` exists and nothing else keeps the dependency locked,
  because deleting a directory another dependency needs would break the next compile.
  - It runs only after the unlock succeeds, as a second queued job. The panel shows
    "Deleted deps/<app>" or the failure. Without the checkbox it shows "deps/ was left as
    it is."
  - It is outside the rollback: Restore puts `mix.exs` and `mix.lock` back, and a
    following `mix deps.get` refetches.
- **Gating.** Applying requires a trusted folder (G9). In restricted mode the remove view
  still plans and shows the usage and lock sections, and the footer offers "Trust this
  folder to remove dependencies".

## Consequences
- Removing a dependency never touches the network.
- The gated test `c15_failed_unlock_restores_mix_exs_and_mix_lock_byte_identical` makes
  `deps.unlock` fail through a project alias. Both files come back byte-identical.
- The prediction can differ from Mix in two cases: a lock written by an older Mix without
  the `optional` flag, or `override: true` games. The panel then shows the real diff,
  which is authoritative.
