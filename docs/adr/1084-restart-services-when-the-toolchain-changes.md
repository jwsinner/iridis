# 1084 — The project's services restart when its toolchain changes

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch I, under spec §13.0 · **Tickets:** hardening I (EXP-06) · **Related:** ADRs 0051, 0134, 1081

## Context
Expert, and the IDE's ExUnit formatter compiled for the project, both run on the
toolchain that was resolved when the project opened. A change of declaration triggers a
re-probe (ADR 0134): an edit to `.tool-versions`, `mise.toml` or `.mise.toml` at the
root. That re-probe resolved the toolchain again and showed the new one in the status bar,
but three things went wrong:
- Expert kept running on the old Elixir and OTP. That gives wrong completion and
  diagnostics, and its build in `.expert/` is compiled for the old OTP.
- The formatter was marked "Preparing" with nothing preparing it. Test runs then waited
  for good.
- An upgrade that removed the resolved install was never noticed, for example
  `brew upgrade elixir` dropping `Cellar/elixir/<old>`. Expert then crashed on each
  restart.

## Decision
- `Toolchain::runs_same_as` compares what affects what runs: the paths of `elixir`, `mix`,
  `iex` and `erl`, the Elixir, OTP and ERTS versions, the toolchain environment, and
  whether the toolchain is usable. It ignores where and how the tools were found, the
  problems and the timings.
- After a re-resolution, a toolchain that does not run the same way reopens the project's
  services. This is the same path the toolchain doctor takes after an install (C-14): a
  fresh resolution, then Expert, the formatter and the probe. The user sees a notice:
  "The project's toolchain changed: restarting Expert". A toolchain that runs the same way
  changes nothing.
- `Toolchain::executables_gone` checks with three `stat` calls whether the resolved
  `elixir`, `mix` or `erl` still exists. When one is gone, the toolchain is resolved again
  as if its declaration had changed. The check runs on every re-probe (in the background),
  when Expert crashes, and on Restart Expert.

## Alternatives considered
- **Restart only Expert on the new toolchain.** The formatter and the cached probe would
  still be for the old toolchain. Reopening keeps one well-tested path.
- **Watch the install directories, or poll `elixir --version`.** The first needs more
  watches outside the project. The second spawns processes on a timer. A removed install
  is caught by the crash it causes, and an install upgraded in place keeps its path and
  version until a re-probe.
- **Re-resolve on every re-probe.** That runs the version manager on each `mix.exs` or
  `mix.lock` save, to catch a rare event.

## Consequences
- An Elixir upgraded in place, at the same path, with no edit to a declaration, is only
  picked up by Refresh Project or by reopening the project.
- Reopening drops the project model for a moment. The outline shows "probing" until the
  new probe finishes. This happens only when the toolchain really changed.
- Tests: `toolchain_changes_are_told_apart` in `crates/ide-mix/src/toolchain/tests.rs`
  covers the comparison and the removed install. The UI wiring in `services.rs` has no
  automated test: driving a re-probe needs a trusted project with a real toolchain. It is
  covered by the reopen path that the toolchain doctor already uses.
