# 0005 — Interim CI tiers and repository hosting

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-01

## Context
tickets.md §3.5 puts the Tier 1 merge gate on a self-hosted runner on the founder's Linux
machine, running as its own OS user with reserved CPU cores and a fixed frequency governor,
so agents can't tamper with the results that block merges. Setting that up needs root
(`useradd`, cpusets, `cpupower`), which the agent session does not have and should not have.
The founder also asked for a Windows demo by the morning, which needs a Windows build
somewhere: this machine has no Windows toolchain.

## Research
- This machine: Ubuntu x86_64, no sudo for agents, Docker present, no mingw/xwin/wine.
- GitHub: the founder's account is authenticated with `gh`; no `iridis` repository existed.
- GitHub Actions: hosted runners for private repos consume account minutes (Windows and macOS
  bill at a higher rate); branch protection rules on private repositories require a paid plan.
- Instruction counts (Callgrind) are deterministic enough to compare base and head on any
  Linux machine; wall-clock numbers are not usable on shared hosted runners.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Private GitHub repo; hosted Linux job as interim merge gate; hosted Windows/macOS on main and weekly; self-hosted runner later | Instruction/allocation counts can still gate; wall-clock deferred until the runner exists | CI works tonight; PRs get checks | — | Hosted minutes; gate is agent-controllable until the runner exists |
| B. Self-hosted runner under the founder's own user now | Wall-clock possible | Works tonight | — | Violates the §3.5 isolation requirement: agents could edit the runner |
| C. No CI until the founder sets up the runner | — | Blocks the Windows demo and all cross-OS checks | — | Delays every ticket's definition of done |

## Decision
Option A. Repository `jwsinner/iridis`, **private** (D2). The `linux` job in
`.github/workflows/ci.yml` runs fmt, clippy, tests, guardrails and cargo-deny on every PR.
The `cross-os` job builds and tests on Windows and macOS on pushes to `main`, weekly and on
demand. A separate workflow builds the Windows demo package (ADR 0007).

## Reasoning
Performance gating that matters most early (instruction and allocation counts) is
deterministic and does not need the isolated runner; only wall-clock micro-benchmarks do, and
none exist yet. Developer experience: CI from the first commit, and the only practical Windows
build path tonight. Option B trades away the property the runner exists for.

## Consequences
- Until the runner exists, the merge gate is a policy: the lead agent merges only PRs whose
  checks are green. Branch protection is added when the plan allows it.
- The founder needs to create the runner user (steps to be written in `perf/machines.md` in
  A-02). When it exists, the `linux` job moves to `runs-on: [self-hosted, linux, iridis-perf]`.
- spec.md and tickets.md moved to `docs/spec/` (A-01 scope).

## How to overrule
Delete or make public the repository; switch the `linux` job to the self-hosted runner.
No code depends on this decision.
