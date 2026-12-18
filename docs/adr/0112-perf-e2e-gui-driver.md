# 0112 — The `perf-e2e` GUI driver: cold and warm, app-data isolation, display, floor, CI

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-13 (extends A-02 / ADR 0042)

## Context
A-13 needs `cargo xtask perf-e2e` to launch the real `iridis` binary on the library fixture,
cold (first-ever open) and warm (reopen), wait for the TTW markers through the exported
trace, and write stage timings, floor, IDE overhead and toolchain time to
`perf/results/<os>/`; nightly on the self-hosted Linux runner, by hand on the founder's
macOS and Windows machines (tickets §3.5 Tier 3). The development host here has no display
and no GPUI dev headers (builds and runs happen in Docker images with Xvfb). The A-02 driver
ran one example binary with a single exit phase.

## Research
- **Isolating "first-ever launch".** The app keeps its session, logs and the compiled ExUnit
  formatter under per-user directories. Overriding `HOME`/`XDG_*`/`LOCALAPPDATA` would also
  move Mix's, Hex's and Expert's own caches for the child processes (Expert rebuilds its
  engine per cache: 23–33 s per cell, A-09), turning a cold IDE run into a cold toolchain
  install. One app-specific variable (`IRIDIS_DATA_DIR`) isolates exactly the IDE's state on
  every OS.
- **What a cold project is.** Expert writes `.expert/` and Mix `_build/` into the project; a
  first-ever open has neither. Deleting `deps/` too would make every cold run fetch from Hex
  (network-bound, not reproducible); A-03 defines the fixtures "with dependencies fetched".
- **Display.** `xvfb-run` per launch would put the X server's start-up between the
  harness's launch timestamp and `main()`. One Xvfb per harness invocation, started before
  the first run, keeps the zero honest. macOS and Windows sessions always have a display.
- **A locale trap found while testing:** in a container without a UTF-8 locale, `elixir`
  prints a latin1 warning that Expert 0.2.6 cannot parse ("Failed to determine Elixir/OTP
  runtime for project"); with `LANG=C.UTF-8` Expert starts. Noted for C-04 (the IDE could
  set `ELIXIR_ERL_OPTIONS=+fnu` for Expert); the harness documents it.
- **GitHub hosted Windows runners** have an interactive desktop session; whether GPUI's
  DirectX path renders there is unknown, so the demo workflow tries the scenario once with
  `continue-on-error`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Scenario fields in `perf/e2e.toml` (`project`, `state = cold/warm`, `prime_args`, `env`, `gui`, multi-phase `exit_after`, per-metric `toolchain`/`split`/`floor`/`requires_toolchain`); `IRIDIS_DATA_DIR` per run; one private Xvfb; `--exe` for a prebuilt binary | Measures the shipped binary; cold isolates IDE state only | One command on every OS; same file drives nightly, Windows CI and the founder's runs | — | Fixture copy per scenario under `target/` |
| B. A separate script per OS (bash/pwsh) around the app | Same | Three scripts to keep equal | — | Drift between OSes |
| C. Cold = new OS user profile / VM snapshot | Truest cold (page cache aside) | Needs admin, slow, not scriptable on the founder's machines | — | — |

## Decision
Option A.
- **Scenarios** (`perf/e2e.toml`): `ttw-floor` (`iridis --perf-floor`, see
  `docs/perf/a-13-ttw.md`), `launch-empty` (`launch.cold`, budgeted fixture `empty`),
  `ttw-library-cold`, `ttw-library-warm`, plus the A-02 `trace-demo` self-test (kept: it runs
  without display or toolchain).
- **Cold:** each run (warm-ups included) gets a fresh `IRIDIS_DATA_DIR`; `_build` and
  `.expert` are removed from the scenario's project copy; `deps/` stay. The file is passed
  on the command line. **Warm:** one data directory and project; the warm-up run (with
  `prime_args`) opens the file and writes the session; measured runs restore it (no file
  argument). The page cache is not dropped (needs root; the founder's runner can add it).
- **Trust:** the ttw scenarios set `IRIDIS_TRUST_FOR_PERF=1` (ADR 0110); metrics marked
  `requires_toolchain` are skipped with a note when no `elixir` is on `PATH`, and their
  phases are dropped from the exit set so the run still ends.
- **Exit:** `IRIDIS_TRACE_EXIT_AFTER` lists every wanted stage; the app quits when the last
  of them is reached, stopping Expert first.
- **Failures:** a failing run (timeout, crash) fails its scenario, the others still run and
  are written; the command exits non-zero.
- **Results:** `<metric>.<state>` plus `.ide`/`.toolchain` (ADR 0111), `floor` and `x_floor`
  where a floor metric applies, `state` per scenario; result schema stays 1 (fields are
  optional and additive).
- **CI:** `perf-nightly.yml` keeps its runner gate (`vars.IRIDIS_PERF_RUNNER`); the runner
  needs Xvfb only if it has no display, and an Elixir cell on `PATH` (documented in
  `perf/machines.md` notes in `perf/README.md`). `demo.yml` gets one informational step on
  the Windows build: `cargo xtask perf-e2e --exe target/release/iridis.exe` for the GUI
  scenarios without toolchain (`continue-on-error`, `--no-write`, summary in the job
  summary); the hosted runner never writes results (§3.5: hosted numbers are not reference
  numbers).

## Reasoning
Performance: the measured binary is the shipped one; cold means the IDE's first-ever state
without pretending Hex and Expert's engine must be reinstalled for every launch; a single
Xvfb keeps process start-up out of nothing it doesn't belong to. Developer experience: one
file and one command on all three OSes (`--exe` measures a downloaded demo build without a
toolchain), per-scenario failure isolation, clear notes for skipped stages.

## Consequences
- `IRIDIS_DATA_DIR` is a general app option (isolated profiles), documented in
  `perf/README.md`.
- A-03's comparator protocol can reuse the cold/warm definitions.
- When C-01 lands, scenarios trust the fixture through the trust store instead of the env
  switch.

## How to overrule
Drop `deps/` in cold runs: add `"deps"` to the cold cleanup in `xtask/src/perf/e2e.rs`.
Measure on hosted Windows for record: remove `--no-write` in `demo.yml` (results would need
a machine label). Replace the private Xvfb with a real display: run with `DISPLAY` set or
`--no-xvfb`.
