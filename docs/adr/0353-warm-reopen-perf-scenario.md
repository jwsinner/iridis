# 0353 — perf-e2e on a project with dependencies: `fixture_project`, a racy-stamp wait for warm scenarios, and the warm-reopen scenarios for the lead

**Status:** proposed (the perf/e2e.toml scenarios below, for the lead). The harness changes are in xtask and accepted.  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-06, under spec §13.0 · **Tickets:** P-06

## Context
P-06's acceptance asks for a perf-e2e scenario for a warm reopen of `phoenix-with-deps`.
The harness could not run one:
- **Projects.** `project = "fixtures/…"` copies a directory of this repository.
  phoenix-with-deps is a fetched fixture (`cargo xtask fixtures fetch`, 2,868 files, 156
  dependencies, 138 MB with `deps/`) under the fixture cache, not in the repository.
- **Racy stamps.** A warm scenario copies the project and starts its warm-up runs right
  away. Every directory is then younger than 2 s, and ide-fs never trusts such a stamp
  (ADR 0301). The warm-up runs saved racy stamps, and every measured "warm" run re-listed
  every directory, so it measured a walk. ide-index's project entry has the same 2 s rule
  for file modification times (ADR 0303).
- **Trials.** perf/e2e.toml is protected, and on this branch's base the only way to try a
  scenario was to edit it.

## Decision
- **`fixture_project = "<name>"`** (xtask `perf/e2e.rs`): the project is the fetched
  fixture, mirrored into `<target>/perf/e2e/<scenario>/project` with `deps/`. Files are
  hard links where the file system allows; otherwise they are copies with the source's
  modification time. Symlinks are recreated, and `_build`, `.expert` and `.elixir_ls` are
  left out. A scenario sets at most one of `project`, `fixture_project` and
  `empty_project`. Hard links share the fixture cache's files, so an editing scenario
  (`IRIDIS_PERF_S2F`) with `fixture_project` is refused. When the fixture is not fetched,
  the scenario is skipped with a note, like a metric that needs a toolchain.
- **Racy wait:** a warm scenario with a project starts its first run 2.1 s after the copy
  (`RACY_WAIT`). This adds 2.1 s per warm scenario and nothing per run.
- **Trial files:** the branch had a `--config <file>` option. Main gained the same thing as
  `--scenarios-file <toml>` meanwhile (Phase E, ADR 0346), so the merge keeps main's
  option and drops `--config`. The measurements below ran with `--config`, which behaves
  identically.
- **Proposed scenarios** (below): `ttw-phoenix-cold` and `ttw-phoenix-warm`. They reuse
  the `ttw.s1.*`/`ttw.s2.*` metric names with fixture `phoenix-with-deps`, so budgets keyed
  by (metric, fixture) apply to them separately from the library's. They add
  `workspace.tree.*` (launch to the first tree in the UI) and `index.workspace.*` (launch
  to `index.workspace_ready`, ADR 0351).
- **No budget change.** GPU runs are not budget evidence (ADR 0331), and on the software
  renderer `ttw.s1` on phoenix-with-deps is the floor plus 10–15 ms, with ±50 ms of noise
  from load bursts on this machine. `index.open_cached` (10 ms, measured by
  `depcache_report`) stays the index's budget. A budget on `index.workspace.warm` would
  mostly measure when `ttw.s1` happened. Proposed once the perf driver records history:
  `ttw.s1.warm` on phoenix-with-deps at the library's ratio to the floor.

## Measurements
Mounted trial copies of the scenarios below (a scenarios file). Main and P-06 interleaved, order
flipped each round, 6 rounds × 3 runs, Intel UHD (TGL GT1, warm shader cache). Values are
p50s over the 5 rounds whose floor was within 10% of the lowest
(`docs/perf/p-06-caches.md` has every metric and the software renderer):

| metric | main | P-06 | paired Δ |
|---|---:|---:|---:|
| `ttw.s1.cold` (phoenix) | 52.7 | 51.3 | −1.0 |
| `ttw.s1.warm` (phoenix) | 51.2 | 47.2 | −3.4 |
| `workspace.tree.warm` | 46.0 | 41.8 | −3.4 |
| `index.workspace.warm` | – | 83.3 | – |
| `index.workspace.cold` | – | 98.8 | – |
| `ttw.s2.cold` / `.warm` | 1000 / 900 | 935 / 938 | −50 / +40 (noise) |

With the scenario's file restored, phoenix-with-deps's tree (1,689 entries) is ready
1–2.5 ms after start whether walked or loaded, far ahead of the first frame. The saved
tree shows on large projects: with 100 k generated files added (102,790 entries) on the
Intel GPU, `ttw.s1` is 46.8 ms warm against 144.2 ms cold (ADR 0354).

The exact text below, appended to a copy of perf/e2e.toml, ran once with `--gpu intel
--runs 3`:
- `ttw.s1.cold` 53.8 ms and `ttw.s1.warm` 45.7 ms (×floor 1.51 and 1.28);
- `workspace.tree` 46.1 and 40.4 ms;
- `index.workspace` 103.0 and 83.5 ms;
- `ttw.s2` 944 and 894 ms.

With `IRIDIS_FIXTURES_DIR` pointing at an empty directory the scenarios are skipped with
the note `skipped (fixture phoenix-with-deps not fetched into … (run cargo xtask fixtures
fetch phoenix-with-deps))`, and the rest of the run goes on.

## Proposed perf/e2e.toml text (append after `ttw-library-git`)
```toml

# ---- Warm reopen of a project with dependencies (P-06, ADR 0353) --------------------------
# phoenix-with-deps is a fetched fixture (`cargo xtask fixtures fetch phoenix-with-deps`);
# both scenarios are skipped with a note when it is not fetched. The copy keeps `deps/`
# (hard links where possible). Cold: a fresh data directory, so the tree is walked and the
# workspace index is built from nothing. Warm: the warm-up runs save the tree (ADR 0350)
# and fill the index caches (ADR 0351); each measured run reopens from them.
# workspace.tree.*: launch to the first tree in the UI (walk or validated saved tree);
# index.workspace.*: launch to the workspace index (project + deps) being published.
[[scenario]]
name = "ttw-phoenix-cold"
description = "time to work, cold: first-ever open of phoenix-with-deps (tree walked, index built)"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}", "{project}/lib/hexpm/accounts/user.ex"]
fixture_project = "phoenix-with-deps"
state = "cold"
fixture = "phoenix-with-deps"
runs = 5
warmup = 1
timeout_s = 120
exit_after = ["editor.file_visible", "index.syntactic_ready", "index.workspace_ready"]

[[scenario.metric]]
name = "ttw.s1.cold"
from = "launch"
to = "editor.file_visible"
split = true
floor = "floor.ttw_s1"

[[scenario.metric]]
name = "ttw.s2.cold"
from = "launch"
to = "index.syntactic_ready"
split = true

[[scenario.metric]]
name = "workspace.tree.cold"
from = "launch"
to = "workspace.walked"

[[scenario.metric]]
name = "index.workspace.cold"
from = "launch"
to = "index.workspace_ready"

[[scenario]]
name = "ttw-phoenix-warm"
description = "time to work, warm: reopen of phoenix-with-deps (saved tree, index from the caches)"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}"]
prime_args = ["{project}", "{project}/lib/hexpm/accounts/user.ex"]
fixture_project = "phoenix-with-deps"
state = "warm"
fixture = "phoenix-with-deps"
runs = 5
warmup = 2
timeout_s = 120
exit_after = ["editor.file_visible", "index.syntactic_ready", "index.workspace_ready"]

[[scenario.metric]]
name = "ttw.s1.warm"
from = "launch"
to = "editor.file_visible"
split = true
floor = "floor.ttw_s1"

[[scenario.metric]]
name = "ttw.s2.warm"
from = "launch"
to = "index.syntactic_ready"
split = true

[[scenario.metric]]
name = "workspace.tree.warm"
from = "launch"
to = "workspace.walked"

[[scenario.metric]]
name = "index.workspace.warm"
from = "launch"
to = "index.workspace_ready"
```

## Alternatives considered
- **A. Copy the fixture (`project = …` pointing outside the repository).** 138 MB copied
  per scenario per invocation, about 1 s. It also changes the files' modification times,
  which defeats ide-index's dependency stat fingerprints on the first run. Rejected for
  hard links with a copy fallback.
- **B. Open the fixture cache in place.** No copy, but the app writes `.expert/`,
  `_build/` and caches next to the project, and a run would change the shared fixture.
  Rejected.
- **C. Back-date the copy's directory times instead of waiting.** No 2.1 s wait, but
  ctime cannot be set, and ide-fs's stamp uses max(mtime, ctime). Rejected.
- **D. A warm scenario in the library fixture only.** It has no `deps/`, so it exercises
  neither the dependency cache nor a realistic tree. Rejected as the only warm scenario.
  `ttw-library-warm` stays.

## Consequences
- The two scenarios add about 30 s to a full perf-e2e run (1 + 5 and 2 + 5 runs, each
  under 2 s, plus the copy and the wait).
- `workspace.walked` now marks the first tree from either source. Its doc comment in
  ide-perf says so.
- If the lead adds `ttw-phoenix-*`, the history gains phoenix-with-deps entries for
  `ttw.s1.*`/`ttw.s2.*` next to the library's.
</content>
</invoke>
