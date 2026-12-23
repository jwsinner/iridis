# 0621 — Journey harness: `cargo xtask journeys | crash | soak` drive the debug binary through the gpui-kit stdin driver, under Xvfb on Linux and natively on macOS

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0620, 0622, 0624, 0625, 0626, 0211

## Context
F-03a needs scripted GUI journeys, crash recovery and a soak run lasting hours. Each must
start from one documented command and run on the founder's Mac, and on Windows where
feasible.

The perf E2E (`xtask/src/perf/e2e.rs`) already starts Xvfb and builds the app, but it
measures and does not drive.

## Research
- **gpui-kit driver** (`GPUI_KIT_DRIVER=stdin`, `driver` feature, debug builds). It reads
  one command per line and answers one JSON line. It clicks at element centres or at
  coordinates, presses keys and types text. Driver screenshots are not implemented on X11,
  so the harness uses ImageMagick `import` instead. The driver exits with 1 on `quit` after
  any failed command, so the harness quits with the app's own Ctrl/Cmd+Q.
- **Elements need `.test_support()`** to be seen. gpui-kit's Button, Checkbox and Input
  already have it; plain clickable `div`s do not (ADR 0622).
- **Hex without hex.pm.** `IRIDIS_HEX_RECORDED` (debug builds) serves recorded API
  answers. A local Hex repository built by `crates/ide-hex/tests/support/fake_hex.exs`
  serves registry and tarball data: `HEX_API_URL`, `HEX_BUILDS_URL` and `HEX_HOME` point
  at a std HTTP server in the harness. That server can stall a path, which the
  mid-fetch kill uses. The phoenix fixture's deps come from the `~/.hex` cache with
  `HEX_OFFLINE=1`.
- **Processes.** Linux reads `/proc`. macOS and other Unix use `ps -A -o pid,ppid,stat,args`
  and `lsof` for fds. Windows has no `ps`; `tasklist` gives no parent pid.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A Rust harness in xtask: build the debug binary with `--features driver`, start it with the driver on stdin, drive it step by step, read the probe (ADR 0620), check the disk, git and the process table; Xvfb when Linux has no display** | Journeys take seconds (apart from Mix compiles) | One command each; failures print the step log, the last state and a screenshot; `--keep` keeps the work dir | — | Debug build only |
| B. Script files of driver commands | — | No conditions or waits on state | — | Brittle timing |
| C. The perf E2E's Xvfb + xdotool | — | Linux only | — | No element ids |

## Decision
- **A.** `xtask/src/journeys/` holds:
  - `app.rs`: the app under the driver;
  - `procs.rs`: the portable process table and usage;
  - `hexrepo.rs`: the local Hex repository;
  - `redact.rs`: canaries (ADR 0625);
  - `flows.rs`: the journeys;
  - `crash.rs` and `soak.rs`.
- **Commands:**
  - `cargo xtask journeys [--only a,b]`;
  - `cargo xtask crash [--only …]`;
  - `cargo xtask soak [--hours N | --minutes N]`.
  - Common options: `--exe <iridis>` (skip the build), `--no-xvfb`, `--keep` and
    `--work <dir>`.
  - Each writes `report.md` and `report.json` with the load average, and exits non-zero
    on a failure.
- **Isolation.** Each journey copies its fixture into the work dir and runs `git init`.
  `IRIDIS_DATA_DIR` is per run, so it has its own settings, trust store, recovery and logs.
  Nothing outside the work dir is written. Hex comes from the recorded data and the local
  repository, never hex.pm.
- **Platforms:**
  - Linux: native with `$DISPLAY`, or under Xvfb, which is started automatically.
    Screenshots need `import`.
  - macOS: native, with the driver's synthetic input. Fds come from `lsof`. Not run
    by F-03a (no Mac here).
  - Windows: `journeys` should build and run. The process checks use `tasklist`, which
    gives no parent pid, so reaping is only checked on Unix.
  - `crash` and `soak` are Unix-only: they need a parent-pid table and SIGKILL. On
    Windows they exit with a message.
- **Owned processes only.** Crash cases kill by pid only processes the run started: the
  IDE, or one of its descendants found in the process table. The system epmd is never
  touched, and it is excluded from the reaping check.

## Consequences
- A journey that needs a plain clickable element needs it observable (ADR 0622).
- Journeys exercise the debug build. Release-only behaviour is the perf E2E's job.

## How to overrule
Remove `xtask/src/journeys` and the three commands in `xtask/src/main.rs`.
