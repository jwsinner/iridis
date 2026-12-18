# 0411 — Terminal shells: the user's shell, login on macOS only, the toolchain's PATH in trusted folders

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-06, under spec §13.0 · **Tickets:** C-06

## Context
A terminal tab should behave like the user's own terminal, in the project root, with the
project's resolved Elixir and Erlang first on `PATH` (the same toolchain Iridis compiles
and tests with, ADR 0051). The app may be started from Finder or a desktop launcher, where
`$SHELL` and the login environment differ from a terminal session.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `$SHELL` if absolute and executable, else the passwd entry (`getpwuid_r`), else `/bin/sh`; `-l` on macOS only (for shells known to take it); Windows `pwsh.exe`, then `powershell.exe` (`-NoLogo`), then `%ComSpec%`. Trusted folders: the toolchain's environment applied on top; untrusted: nothing added (ADR 0415). Always `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=Iridis`; other terminals' identity variables removed** | One spawn per tab | Matches Terminal.app/iTerm (login shells on macOS) and VS Code's defaults; `which elixir` gives the project's toolchain | Prompt, colours and rc files as the user configured them | macOS login zsh runs `path_helper` (`/etc/zprofile`) and often `brew shellenv`, which can put `/opt/homebrew/bin` before our toolchain dirs |
| B. A fixed shell (`/bin/bash`, `cmd.exe`) | Same | Surprising for zsh/fish users | Loses the user's prompt | — |
| C. Login shell everywhere | Same | Linux desktop sessions already ran the login profile; a second run duplicates PATH entries and slows start | — | — |
| D. Shell integration (ZDOTDIR / `--rcfile` shim that re-prepends our PATH after the user's rc) | Same | Fixes the macOS reordering | — | Writes temporary rc files; per-shell scripts; deferred |

## Decision
Option A (`ide_term::shell::user_shell`, `shell_command`, `terminal_env`). Run
configurations do not go through a shell: their command is built by
`ide_mix::run_config::command_spec` from the toolchain (ADR 0414) and gets the same
`terminal_env`.

## Consequences
- Deferred: re-applying the toolchain PATH after a macOS login profile reorders it (option
  D). The founder's macOS check includes `which elixir` in a new terminal.
- Signals (found by the Q-01/C-03 lane): an ignored signal disposition survives exec, so
  an IDE started with SIGINT ignored (`nohup`, `cmd &` from a non-interactive script, some
  launchers) handed SIG_IGN to the shell and every job, and Ctrl+C did nothing. ide-proc's
  Unix PTY spawn now resets signals 1–31 (except SIGKILL and SIGSTOP) to SIG_DFL and
  clears the signal mask in the child before exec, as a terminal emulator does for its
  shell. Test: `pty_ctrl_c_works_when_ide_ignores_sigint` runs a helper with SIGINT
  ignored; Ctrl+C must end `sleep 60` in a PTY shell and a bare PTY `sleep` (it times out
  without the reset). Pipe mode is unchanged: it keeps the posix_spawn fast path, so a
  pipe-mode child of an IDE that ignores SIGINT still ignores `interrupt()`.
- Windows: ConPTY via ide-proc; PowerShell 7 if installed. Type-checked and linted for
  `x86_64-pc-windows-msvc`; the founder verifies it.
