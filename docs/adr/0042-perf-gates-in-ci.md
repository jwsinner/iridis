# 0042 — Where the performance gates run, base vs head, nightly results and the ratchet

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-02

## Context
tickets.md §3.5 puts instruction counts, allocation counts and wall-clock micro-benchmarks
in the Tier 1 merge gate on a self-hosted runner, and end-to-end runs in Tier 3 (nightly on
Linux, weekly on macOS and Windows), with a ratchet that opens PRs and waivers that expire.
ADR 0005: there is no self-hosted runner yet; hosted minutes are limited. The base of a
comparison must be built and measured somewhere.

## Research
- Callgrind counts are deterministic: hosted runners give the same numbers as the founder's
  machine for the same build (verified: repeated runs are identical), so the instruction gate
  can run hosted now without losing meaning. Measuring base and head here (one crate, five
  benchmarks) takes about 5 s after the build; a hosted job is dominated by setup and the
  bench-profile build (estimated 3–5 min cold, less with `rust-cache`; not yet measured).
- Wall clock on shared hosted VMs varies by tens of percent; a 5% gate there would be noise.
- Base measurement options: (a) gungraun/criterion named baselines in the target directory,
  produced by checking out the base in place (mutates the developer's tree); (b) a separate
  git worktree for the base sharing the target directory (dependencies built once; the base's
  workspace crates get their own artifacts because their paths differ); (c) a base result
  committed to the repository (stale as soon as main moves, and a second source of truth).
- Found while testing (b): cargo hashes a path package's artifacts by its path relative to
  the workspace root, so the base worktree and the working tree map `crates/ide-perf` to the
  same artifact slot, and cargo's mtime freshness check handed the base run the head's
  binary. Appending build metadata to the base checkout's package versions
  (`0.0.1+iridis-base`) gives base packages their own artifacts (verified: distinct hashes,
  only workspace crates rebuilt, registry dependencies shared); version requirements ignore
  build metadata. A separate target directory would also work but builds every dependency
  twice (gigabytes once the GUI has benchmarks).
- Nightly results must accumulate for the ratchet's seven-run window. Committing them to
  `main` needs a PR per night (noise) or a bot with push rights to `main`.
- GitHub: `if:` on a job using `vars.*` skips it without consuming minutes; `runs-on` accepts
  an expression; PRs opened with `GITHUB_TOKEN` do not trigger other workflows.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Instr gate on every PR (hosted now, runner when enabled), wall gate and nightly runner-only behind `vars.IRIDIS_PERF_RUNNER`; base from a worktree, cached per commit; nightly history on a `perf-results` branch; ratchet PRs only when there is something to tighten | Every PR is instruction-gated from today; wall clock only where it is meaningful | One command locally and in CI (`cargo xtask bench instr`); local re-runs only re-measure head | — | Hosted gate is agent-controllable until the runner exists (as ADR 0005) |
| B. Everything waits for the runner | No gate at all for now | — | — | Hot code lands ungated |
| C. Wall clock on hosted too | Noisy failures or a threshold too loose to matter | Flaky CI | — | Minutes |
| D. Nightly results PR to `main` every night | Same data | A PR a day to merge | — | Review fatigue |

## Decision
Option A.
- `ci.yml` job **`bench-instr`** (PRs and manual): runs `cargo xtask bench instr --selftest`
  (the gate must still fail a slowed sample) and `cargo xtask bench instr` (head = the PR's
  merge commit, base = its merge base with `origin/$GITHUB_BASE_REF`). On `ubuntu-24.04` with
  `apt-get install valgrind` until `vars.IRIDIS_PERF_RUNNER == 'true'`, then on
  `[self-hosted, linux, iridis-perf]`.
- `ci.yml` job **`bench-wall`**: runner only; locks the governor and turbo with a root-owned
  script, runs `cargo xtask bench wall` pinned with `IRIDIS_BENCH_CPUS`, unlocks.
- **`perf-nightly.yml`**: runner only; `perf-e2e` writes into a worktree of the
  `perf-results` branch and pushes it; `perf ratchet --write --pr-body` reads that history and,
  if a budget qualifies, opens a PR to `main` with the budget change and the result files.
- Allocation tests run in the normal `linux` test job (they are ordinary tests).
- `check-budgets` and `check-waivers` run in the `linux` job, so an expired waiver fails CI.
- Locally (Tier 0) the same commands run; Valgrind comes from Docker when not installed.
- The base is built from a worktree at `target/perf/base-src` whose package versions are
  tagged `+iridis-base`, sharing the target directory; its counts are cached per commit.

## Reasoning
Performance: the gate that can be trusted on any machine (instructions) is on from the first
hot crate; the one that can't (wall clock) waits for controlled hardware instead of producing
noise. Developer experience: one xtask command per gate, identical locally and in CI, with a
Markdown report for the PR description; base results cached so iterating on a change costs
one head run. The `perf-results` branch keeps nightly history without daily PRs; the founder
sees a PR only when a budget can be tightened.

## Consequences
- The founder enables the runner jobs with repository variables (`perf/machines.md`).
- Hosted `bench-instr` adds one job per PR (estimated 3–5 min, mostly the bench-profile
  build, cached by `rust-cache`); it builds only packages that have `instr_*` benchmarks.
- ADR 0012's A-10 scenarios now have instruction-count benchmarks
  (`crates/ide-index/benches/instr_index.rs`: one-character reparse, deferred reparse,
  whole-file extraction, 60-line highlight window; deterministic across runs). The
  percentile example `bench_index` stays for wall-clock p95 against `index.reparse` until a
  `wall_*` port; ide-index's allocation test keeps its own allocator because it also counts
  tree-sitter's C allocations, which `ide_perf::alloc` doesn't hook.
- When the repository becomes public, nothing changes here: performance stays on the runner
  except the deterministic instruction gate.

## How to overrule
Remove the `bench-instr` job to save minutes until the runner exists, or set
`IRIDIS_PERF_RUNNER` to move it; change the nightly to commit to `main` by replacing the
"Record the result" step.
