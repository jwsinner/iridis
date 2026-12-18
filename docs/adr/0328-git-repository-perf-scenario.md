# 0328 — A perf-e2e scenario in a git repository: `git = true` for the harness, and the scenario TOML for the lead

**Status:** accepted (the lead applied the scenario to perf/e2e.toml at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** C-09 GUI (badges and status must not delay startup), B-06

## Context
Since the C-09 GUI, opening a folder that is a git repository does more work: discovery,
the status service's first status, Files badges, the CHANGES rows, and the change markers
of the restored file. All of it runs off the UI thread (ADR 0320). None of the perf-e2e
scenarios measures it. perf-e2e copies `fixtures/library` into
`<target>/perf/e2e/<scenario>/project`, which is not a repository, so every `ttw.*` run
takes the "no repository" path. The `.git` of the Iridis checkout is not used either:
discovery starts at the copy and stops at the first `.git`, and the copy lives in the
target directory, outside the checkout.

## Research
- Measured by hand before this ADR (docs/perf/c-gui.md): on `big100k` (100k tracked files,
  81 changes) the first status arrives 97–159 ms after discovery and the badges and rows
  build in 0.7–1.1 ms on a background thread. On the library fixture the first status takes
  about 5 ms after discovery. The UI thread does two `Arc` swaps.
- A mounted copy of perf/e2e.toml with the scenario below ran on both binaries: 3
  interleaved rounds, plus 20 alternating runs of each binary with and without `.git`.
  `ttw.s1` p50 was the same with and without a repository (new: 113.5 with, 123.0 without;
  main: 117.6 with, 115.5 without; minimums 92–97 ms). The machine's load average was
  15–20, so round-to-round noise is ±30 ms.
- Making the fixture a repository in the harness needs `git` on PATH. Both run images have
  git 2.43. Fixed identity and dates, and `GIT_CONFIG_GLOBAL=/dev/null`, make the
  repository the same on every machine.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Harness fields `git = true` and `git_modify = [...]`. The project copy is re-initialised once per invocation, with one commit, then the listed files get a line appended. A scenario `ttw-library-git` measures `ttw.s1.git` and `ttw.s2.git`** | Guards the real path: discovery, service start and first status run while the file opens | Two TOML fields; one function, `git_init`, unit-tested | — | Needs `git` on PATH (an error names it) |
| B. Commit a `.git` directory into `fixtures/` | Same | A repository inside the repository; git refuses to add it without tricks | — | Fixture churn, platform line-ending issues |
| C. In-app phase `git.badges_shown` and a metric to it | Would also time "badges visible" | Adds a `Phase` variant in ide-perf; the P-05 lane is adding phases in the same file now | — | Merge conflicts; the end point depends on the status service's thread scheduling and is not a user-facing milestone in the spec |
| D. Nothing; rely on hand runs | — | Regressions show up only when someone measures | — | Startup work creeps in unseen |

## Decision
Option A. `xtask/src/perf/e2e.rs` gets `git` and `git_modify` (validated: `git` needs a
`project`, `git_modify` needs `git`) and `git_init`. It has a unit test,
`git_init_commits_once_then_modifies`. Option C can follow once P-05's phase changes have
landed, if "badges visible" turns out to need a number.

The exact text to append to `perf/e2e.toml`. It was validated by perf-e2e, which ran it from
a copy of the file mounted over `perf/e2e.toml`:

```toml
# ---- Time to work in a git repository (Phase C GUI, ADR 0328) -----------------------------
# The library fixture as a git repository: one commit, then two files changed. On open the
# app discovers the repository, starts the status service after the first tree, and builds
# Files badges and the CHANGES list off the UI thread. ttw.s1 and ttw.s2 must not wait for
# any of it: compare with ttw-library-cold (same project, no repository).
[[scenario]]
name = "ttw-library-git"
description = "time to work, cold, in a git repository with working-tree changes"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}", "{project}/lib/sample_bank/account.ex"]
project = "fixtures/library"
git = true
git_modify = ["lib/sample_bank/account.ex", "lib/sample_bank.ex"]
state = "cold"
env = { IRIDIS_TRUST_FOR_PERF = "1" }
fixture = "library"
runs = 5
warmup = 1
timeout_s = 120
exit_after = ["editor.file_visible", "index.syntactic_ready"]

[[scenario.metric]]
name = "ttw.s1.git"
from = "launch"
to = "editor.file_visible"
split = true
floor = "floor.ttw_s1"

[[scenario.metric]]
name = "ttw.s2.git"
from = "launch"
to = "index.syntactic_ready"
split = true
```

No budget is proposed. perf/budgets.toml has no `ttw.s1`/`ttw.s2` budget yet. When one is
added for `library`, give `ttw.s1.git` and `ttw.s2.git` the same thresholds: a repository
must not cost startup time.

## Reasoning
1. **Performance.** The scenario covers the one path the C-09 GUI adds to every open of a
   real project. The changed files exercise badges, the CHANGES rows and the markers of the
   opened file (`account.ex` is both opened and modified). It exits at `ttw.s2`, so it
   costs about as much as `ttw-floor`, with no Expert wait.
2. **Developer experience.** The fixture stays a plain directory. The repository is built
   from it on each invocation, so editing the fixture needs no git step.
3. **UI polish.** —

## Consequences
- perf-e2e needs `git` on PATH for this scenario only.
- The scenario's copy has a `.git` directory. `sync_dir` keeps it between invocations, and
  `git_init` deletes it and starts again.

## How to overrule
Drop the scenario from perf/e2e.toml. The harness fields cost nothing when unused. To
remove them, delete `git`, `git_modify` and `git_init` from `xtask/src/perf/e2e.rs`.
