# 0626 — Crash recovery is checked by five kills of processes the harness owns, each followed by checks on the disk, the process table and the next start

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0123, 0152, 0211, 0312, 0313, 0402, 0486, 0510–0517, 0620, 0621

## Context
Spec §9.2 and G7 say user work survives crashes of the UI, the host, Expert and the
probe. F-03a asks for these kills:

- the IDE mid-edit, mid-fetch and mid-generate;
- the runtime helper;
- Expert.

After each kill, owned processes must be reaped, and state and unsaved text restored.

The runtime helper is Erlang code loaded into the user's own VM, so "kill the helper"
means killing that VM's `beam.smp`.

## Research
- **Unsaved text.** It survives through `ide-doc` snapshots, written about once a second
  (ADR 0123). The startup dialog offers them (ADR 0152).
- **Reaping.** On Unix the reaper (ADR 0211) kills owned trees when the IDE dies. Windows
  uses `KILL_ON_JOB_CLOSE`.
- **Add Dependency** writes `mix.exs` atomically and runs `mix deps.get`. Its undo
  snapshot lives in memory (ADRs 0312, 0313, 0402).
- **Generators** run in a scratch mirror under a lock (ADRs 0510–0517). Nothing touches
  the project until Apply.
- **Chaos tools such as Gremlin** kill at random. Deterministic kill points are
  reproducible, and their checks are exact.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Five scripted cases with fixed kill points:** <ul><li>mid-edit: after the snapshot tick</li><li>kill-expert</li><li>kill-runtime-vm</li><li>mid-generate: while the scratch run works</li><li>mid-fetch: while the local Hex server stalls the tarball</li></ul>Each kill is SIGKILL by pid, of the IDE or one of its descendants. Each is followed by checks: every descendant seen is gone (epmd excepted); the project is byte-identical, or holds exactly the atomic step; the next start restores the work, and the feature still works | Each case takes seconds to minutes | Reproducible, with exact failures | — | Unix only (SIGKILL and a parent-pid table) |
| B. Random kills during the soak | — | Hard to reproduce | — | Checks must be loose |
| C. In-process fault injection | — | Does not test a real crash | — | — |

## Decision
- **A**, in `xtask/src/journeys/crash.rs` (`cargo xtask crash`). Each case checks the
  following.

**mid-edit.**
- No file changed.
- No owned process is left.
- The restart offers Restore. Restore brings back the unsaved line, still unsaved.
- Save writes it, and no held snapshot is left.

**kill-expert.**
- The unsaved text is intact.
- Expert restarts with a new pid and reaches "ready".
- Save works.

**kill-runtime-vm.**
- The run shows it exited.
- A new Run attaches.
- Stop leaves no owned process.

**mid-generate.**
- The project is byte-identical.
- No owned process is left.
- After a restart the generator previews again: its scratch lock is not left held.
- Apply writes the migration.

**mid-fetch.**
- `mix.exs` holds the whole edit.
- `mix.lock` is untouched.
- After a restart, Mix: Get Dependencies fetches the dependency.

## Findings
- **Fixed: Stop during a node refresh was dropped.** "Stop" or "Detach" pressed while a
  NODES refresh had the run (about every second while the runtime view is open) showed
  "Busy; try again in a moment" and did nothing. It is now queued and done when the run
  comes back (`runtime_ui::Slot::queued`). kill-runtime-vm found it.
- **Open: the fetch's undo offer does not survive an IDE crash.** A crash mid-fetch
  leaves `mix.exs` with the new dependency and `deps/` without it. That is consistent:
  the edit was one atomic write. But the fetch panel's "Undo the change" (ADR 0402) lived
  in memory and is gone after the restart. The user sees the dependency declared and
  unfetched. Mix: Get Dependencies, or editing `mix.exs`, resolves it.

  Persisting the fetch transaction (a small journal in the data dir, offered at startup
  like recovery snapshots) belongs to the C-13 area, and is listed for F-05's known
  limitations.

## Consequences
- `cargo xtask crash` is Unix-only. Windows relies on `KILL_ON_JOB_CLOSE` and is not
  exercised.
- The local Hex server's stall makes mid-fetch deterministic. No hex.pm traffic.

## How to overrule
Remove `crash.rs` and the `crash` command.
