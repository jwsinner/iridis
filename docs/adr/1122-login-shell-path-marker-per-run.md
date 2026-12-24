# 1122 — The login-shell `PATH` capture uses a marker unique to each run

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (JB-28, ELS-06, IEX-10) · **Related:** ADR 0370

## Context
A GUI launch reads `PATH` from the user's login shell, between two markers in its output.
Shell start files print things: motd, `fortune`, iTerm2's OSC 1337 sequences, a `read`
prompt. The marker was a fixed string, `__IRIDIS_PATH__`. A start file that printed it
(a dotfile that copied a snippet, or a test of the IDE itself) made the capture take its
text as `PATH`. On main the test's decoy gave `PATH=/decoy/bin`. The JB-28 catalogue
entry said "Covered", but no test ran a login shell at all.

## Decision
The marker is `__IRIDIS_PATH_<pid>_<nanoseconds hex>__`, made for each call and passed to
the shell as an argument. Only text between two copies of it counts. Stdin stays closed,
so a `read` in a start file gets end-of-file. While here, OTP versions are parsed from the
first word, so a patched install's `OTP_VERSION` (`26.2.5.6 **`) reads as 26.2.5.6 and
matches a `.tool-versions` that declares it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A marker unique to each run** | Free | Exact `PATH` whatever the start files print | — | None found |
| B. Write `PATH` to a temp file from the shell | One file per launch | Same | — | A start file that `exit`s early leaves a stale file to clean |
| C. `env -0` after the start files | Free | Gives every variable, not only `PATH` (ADR 0370 takes only `PATH`) | — | Bigger change during hardening |

## Tests
`crates/ide-mix/src/toolchain/tests.rs::noisy_login_shell_gives_the_exact_path` (a fake zsh
printing OSC 1337, a motd, a `read` prompt and a decoy marker; it sets `SHLVL=7`), which
failed on main. `::install_layouts_resolve_statically` (a Homebrew HEAD keg, a patched OTP,
Windows `Program Files`, a kerl build with a space).
`crates/ide-mix/src/version.rs::otp_versions_as_installs_write_them`, which failed on main
(left `(26, "26.2.5.6 **")`).
