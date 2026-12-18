# 0386 — "Add to my shell profile" is a separate opt-in per shell that shows the exact lines first, writes a marked block with a backup, and can be removed

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14

## Context
Iridis uses an installed toolchain without any shell change (ADR 0385). A user who also
wants `elixir` and `mix` in their terminals needs the bin directories on the shell `PATH`.
The ticket: a separate opt-in that shows the exact lines first; no shell file changes
without it.

## Research
- The official installer prints `export PATH=$HOME/.elixir-install/installs/otp/<v>/bin:
  $PATH` (and the Elixir one) for the user to add; it edits nothing.
- rustup, Homebrew's installer and mise edit (or offer to edit) profiles: rustup writes
  `. "$HOME/.cargo/env"` into `.profile`, `.bashrc`, `.zshenv`; Homebrew prints the
  `brew shellenv` lines. Marked blocks (`# >>> conda initialize >>>`) make later edits
  and removal safe.
- Which file: zsh reads `$ZDOTDIR/.zshrc` for interactive shells; macOS Terminal opens
  login shells, so bash there reads `~/.bash_profile`, while Linux terminals read
  `~/.bashrc`. fish reads every file in `$XDG_CONFIG_HOME/fish/conf.d/`. Windows has no
  rc file; new terminals read the user `Path` in `HKCU\Environment` (REG_EXPAND_SZ),
  announced with `WM_SETTINGCHANGE "Environment"`.
- A user's rc file may be a symlink into a dotfiles repository.

## Alternatives
- **A. A per-shell row showing the exact block, with "Add These Lines" / "Remove"**
  (chosen).
- **B. Only show the lines to copy.** Safe, but the founder asked that Iridis do the PATH
  work.
- **C. Edit every profile silently after install.** Violates the opt-in rule.

## Decision
- Shells offered: those detected (`$SHELL`, plus existing `.zshrc`/`.bashrc`/fish config;
  on Windows the user `Path`).
- Lines: bash/zsh, a block between `# >>> Iridis: Elixir and Erlang/OTP >>>` and
  `# <<< Iridis: Elixir and Erlang/OTP <<<` with one `export PATH="<elixir bin>:<otp
  bin>:$PATH"` (paths under the home written as `$HOME/...`); fish, its own file
  `conf.d/iridis-elixir.fish` with `set -gx PATH "<elixir bin>" "<otp bin>" $PATH`;
  Windows, the two directories prepended to the user `Path`, existing value kept
  unexpanded (`RRF_NOEXPAND`).
- Writing: the symlink's target is edited; the previous file is saved as
  `<file>.iridis-backup`; the new content is written to a temporary file and renamed over
  (permissions kept). An existing Iridis block is replaced, not duplicated. Remove takes
  the block (and the blank line before it) out.
- The view shows the file path and the exact lines before the button, and the result
  after ("Added to … (previous version saved as …). New terminals use it.").

## Reasoning
The user sees exactly what changes and where, can undo it, and a later install (new
version) replaces the block instead of stacking `PATH` entries.

## Consequences
- Unit tests: splice add/replace/remove, the bash/zsh/fish lines, symlinked rc, backup.
  The gated clean-account test asserts no rc file is created by installing.
- The Windows registry path compiles and is checked by `cargo xwin clippy`; it is
  verified on Windows by the founder.

## How to overrule
Hide the AddToShellProfile action in `doctor::report` to offer copy-only lines.
