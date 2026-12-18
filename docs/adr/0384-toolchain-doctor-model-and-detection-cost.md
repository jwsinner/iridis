# 0384 — The doctor's model is built off the UI thread from the resolution the IDE already makes; detection adds no work to the open path; proposed budget `toolchain.detect`

**Status:** proposed (the budget text is for `perf/budgets.toml`, a protected path; the rest is accepted)
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14

## Context
The doctor view needs: what was found (Elixir, Erlang/OTP, Mix), versions, where each came
from (PATH, asdf, mise, Homebrew, `~/.elixir-install`, login shell), what the project asks
for, mismatches, the support-window cell, Expert support, problems with fixes, installs
under the root, and the actions. Acceptance: detection adds nothing to `ttw.s1`. The
ticket names a new measured metric `toolchain.detect`.

## Research
- The open path (ADRs 0110, 0333): `ttw.s1` (first frame with the project's files) does
  not wait for the toolchain; the toolchain resolves on the services' background
  pipeline (trusted) or the background executor (restricted) and reaches the status bar
  later. So detection cannot delay `ttw.s1` unless it runs on the UI thread or competes
  with the prefetch.
- What C-14 adds to that background work in the common case (a toolchain found):
  `Layout::from_env` (two environment lookups) and one `is_usable` check. Only when
  nothing usable is found does the fallback list `~/.elixir-install`.
- The doctor's extra reads (version files, installs, platform) happen only when the doctor
  is open, on the background executor.
- Measured (host release build, `examples/detect.rs`, n = 200, loaded 16-core machine),
  restricted resolution with fallback + doctor report:

  | Case | resolve p50 / p95 | report p50 / p95 |
  |---|---:|---:|
  | nothing installed, bare `PATH` | 0.117 / 0.134 ms | 0.108 / 0.123 ms |
  | Elixir on `PATH` (Elixir 1.20.5, OTP 29.2) | 0.289 / 0.321 ms | 0.120 / 0.134 ms |
  | fallback to an installed pair | 0.366 / 0.391 ms | 0.173 / 0.186 ms |

  First calls 0.33–0.50 ms (cold page cache for the directories). Spawned processes: 0.
- `ttw.s1`: interleaved perf-e2e rounds, main against this branch, are in
  [docs/perf/c-14-toolchain.md](../perf/c-14-toolchain.md): no difference beyond noise.

## Alternatives
- **A. Build the report from the `Toolchain` the services already resolved, plus a few
  file reads, when the doctor opens** (chosen).
- **B. A separate detection pass at startup** (all managers, all locations) for a richer
  report. Duplicates ADR 0051's work and costs on every launch for a view most users
  never open.

## Decision
- `doctor::report(&Input)` is a pure function of the resolved `Toolchain`, the installs,
  the requested versions and the platform. Health: **Ready** (usable, matches the request),
  **Attention** (usable, but a version mismatch, a resolution warning, Expert unsupported, or only from
  the install directory), **Missing** (not usable). Actions: Install (selection, suggested
  by which file, pinned or not), Find and install (request outside the offline catalog),
  the version manager's own install command (asdf/mise declared but missing), Add to my
  shell profile (toolchain from the install directory). Unsupported platforms carry the
  message from ADR 0381 and no Install.
- `doctor::text` gives the same as copyable text, followed by ide-mix's diagnostics.
- The GUI computes it on the background executor (ADR 0387).
- **Proposed budget** (for the lead to add to `perf/budgets.toml`, exact text):

```toml
# Toolchain detection for a restricted project (C-14, ADR 0384): ADR 0051 resolution with
# the ~/.elixir-install fallback (files only, no process) plus the doctor's report, host
# release build, off the UI thread (never on the ttw.s1 path). Measured by
# `cargo run --release -p ide-toolchain --example detect -- fixtures/library` with nothing
# installed, with a PATH toolchain and with an installed pair; the budget applies to each.
# Measured 2026-12-18: p95 0.26-0.58 ms (resolve + report).
[[budget]]
metric = "toolchain.detect"
fixture = "library"
percentile = 95
unit = "ms"
threshold = 5.0
```

  The threshold leaves room for slower disks and Windows file-system calls (about 10× the
  Linux measurement); the property that matters, no effect on `ttw.s1`, is checked by the
  perf-e2e scenarios that already have it.

## Reasoning
Reusing the resolution keeps the doctor consistent with what the IDE actually runs, and
keeps startup unchanged. Half a millisecond off the UI thread is not worth a startup pass.

## Consequences
- The doctor shows what ADR 0051 found; it does not enumerate every installed manager
  version (asdf's other installs, for instance).
- A trusted resolution includes the version probe (one `elixir` start, 190–540 ms
  measured); that cost already existed and is unchanged.

## How to overrule
For a startup detection pass, call `doctor::report` from `Pipeline::start` and keep the
result in `ProjectServices`.
