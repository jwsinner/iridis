# 1332 — At a system end the recovery folder is released once, after every window; a failed snapshot is not counted as kept

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AF, under spec §13.0 · **Tickets:** hardening AF (independent review of batch AC, finding 3) · **Amends:** ADR 1300 (decision 3) · **Related:** ADRs 1075, 1331

## Context
Every window's `DocStore` writes to the one recovery folder of the running Iridis
(`run-<pid>-<n>/`, ADR 1075). ADR 1300's `Editors::keep_for_system_end` ran per window and
ended with `release_instance_dir()`, which removes `owner.lock` and the folder when no
snapshot is in it. The review's simulation: with two windows, the first one (clean) removes
the folder before the second one writes; `write_snapshot` does not make the folder again, so
the second window's writes fail with `NotFound`, while their acknowledgements still counted
as done and the log said the text was kept.

**Verdict: latent.** Iridis opens one workspace window per process (`main.rs`; there is no
New Window command), so the race cannot happen today. Its second half is real with one
window: a snapshot write that fails (the folder gone, a full disk, a quota) was counted as
kept. `ide-doc` test `snapshot_all_reports_a_write_that_failed` on main (d0ffff7): "snapshot_
all said the text was written; on disk: false".

## Decision
1. `Editors::keep_for_system_end` no longer releases the folder. `system_end::on_quit`
   releases it **once, after every window**, and only when every window's snapshot writer
   finished and was joined.
2. A snapshot is counted as kept only when the writer acknowledged it as written (ADR 1331).
3. The writer does not make a missing instance folder again: a folder without its
   `owner.lock` is what triage takes as a dead Iridis's (ADR 1183), so a re-made one could be
   claimed by another Iridis while this one is still writing to it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Release once after every window; count only acknowledged writes (chosen)** | — | Ready for several windows; the log is true | — | — |
| B. A per-window folder | — | — | — | Changes the recovery layout and triage (ADR 1075) for a case that does not exist yet |
| C. Make the folder again in `write_snapshot` | — | — | — | Races triage (decision 3) |

## Tests
- `ide-doc` `tests/recovery.rs::snapshot_all_reports_a_write_that_failed` (main: reported
  written; now `false`, and the system end logs it as "not written in time").
- Crash cases `sigterm-mid-edit`, `sighup-mid-edit`, `display-gone-mid-edit` and the
  batch AF cases (one window) pass: the folder holding the kept text stays, and the next
  start offers it.
- Two windows: not testable end to end (Iridis cannot open a second workspace window).
