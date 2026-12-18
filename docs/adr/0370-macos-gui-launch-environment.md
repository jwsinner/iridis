# 0370 — A Finder launch gets the PATH entries and locale a login shell would have, from files, at startup

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** macOS prep lane (Claude) under spec §13.0 · **Tickets:** macOS test build; C-14 (toolchain doctor and installer) extends this

## Context
An app opened from Finder, the Dock or Spotlight is started by launchd. It gets launchd's
environment, not the user's shell's:
- `PATH` is `/usr/bin:/bin:/usr/sbin:/sbin`. Not even `/usr/local/bin` is there. A
  terminal gets more from `path_helper` (`/etc/paths`, `/etc/paths.d/*`), which
  `/etc/zprofile` runs, and from the user's `~/.zprofile` / `~/.zshrc`. On Apple Silicon,
  Homebrew lives in `/opt/homebrew/bin`, and only `eval "$(brew shellenv)"` in
  `~/.zprofile` puts it on `PATH`.
- No `LANG`, `LC_ALL` or `LC_CTYPE`. Terminal.app sets `LANG` (for example `en_US.UTF-8`)
  when it starts a shell. A Finder-launched app has none, so every BEAM it starts runs in
  the C locale. File names stay UTF-8 (on macOS the BEAM always uses UTF-8 for them), but
  IEx in the CONSOLE terminal takes the terminal for non-Unicode, and non-ASCII input and
  output degrade to escapes.

What Iridis already does (ADR 0051): resolution searches the inherited `PATH`. A project's
declarations (`.tool-versions`, `mise.toml`, global `~/.tool-versions` and mise
`config.toml`) select mise or asdf, and `Manager::find_executable` looks for those in their
usual places (`~/.local/bin`, `/opt/homebrew/bin`, `~/.asdf/bin`, …) even when `PATH` lacks
them. For a trusted project with Elixir or `erl` still missing, it reads the login shell's
`PATH` (`$SHELL -l -i -c`) and warns. Expert gets a UTF-8 `LC_CTYPE` from ide-lsp (ADR 0240).
Mix jobs, tests, Run and IEx don't.

The gap is the most common macOS setup: Homebrew's `elixir` and `erlang` with no version
manager. From Finder:
- in restricted mode the status bar says "Elixir not found";
- trusted, every resolution starts a login shell (100 ms to over 1 s with oh-my-zsh) and
  shows a warning, though nothing is wrong.

The founder asked (C-14) that the IDE find Elixir and do the PATH work for every process it
starts. The coordinator asked this lane for the smallest solid piece, behind one function,
that C-14 can extend.

## Research
- **VS Code** (`resolveShellEnv`): on macOS and Linux, when the app was not started from a
  terminal, it runs `$SHELL -i -l -c` with a 10 s timeout, takes the whole environment, and
  shows an error if that fails. **Zed** runs the login shell at startup on macOS for the
  same reason. **JetBrains** IDEs load the shell environment at startup
  (`EnvironmentUtil`). All three pay a shell start on every launch, and all three run the
  user's rc files.
- `path_helper` is plain files: `/etc/paths` (by default `/usr/local/bin`, `/usr/bin`,
  `/bin`, `/usr/sbin`, `/sbin`), then each file in `/etc/paths.d` in name order. Installers
  register here, for example MacTeX (`/Library/TeX/texbin`) and Wireshark.
- Homebrew's documented prefixes are `/opt/homebrew` (arm64) and `/usr/local` (x86_64).
  MacPorts uses `/opt/local`. Nix uses `~/.nix-profile/bin`, `/etc/profiles/per-user/$USER/bin`
  (nix-darwin, home-manager), `/run/current-system/sw/bin` and
  `/nix/var/nix/profiles/default/bin`. mise's installer and pipx use `~/.local/bin`.
- `launchctl config user path …` changes launchd's `PATH`, but it needs admin rights and a
  reboot. Not something to ask testers to do.
- Process environment and threads: `std::env::set_var` is `unsafe` in edition 2024
  because another thread may read the environment at the same time. Right after
  `perf::start` in `main`, ide-ui has no other thread: `ide_perf::init` and the trace
  recorder spawn none, and logging, GPUI and the prefetch start later.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Keep ADR 0051 as is (login shell only when trusted and missing) | Shell start on every trusted resolve for Homebrew users | Restricted mode says "not found"; jobs run with the C locale | A warning for a correct setup | — |
| B. Run the login shell at every launch, like VS Code and Zed | 100 ms – 1 s+ of shell start per launch, which the first toolchain resolve waits for | Gets everything the shell sets (`MIX_HOME`, proxies, `ERL_AFLAGS`) | No warning | Runs the user's rc files on every launch, including for untrusted projects; hangs need a timeout |
| **C. From files, at startup: append the missing `path_helper`, Homebrew, MacPorts, Nix and `~/.local/bin` directories to `PATH`, and set `LC_CTYPE` when no locale is set, in Iridis's own process; keep A's login shell as the last resort** | One read of `/etc/paths`, one listing of `/etc/paths.d`, about 15 `stat`s: microseconds, no process | Homebrew/MacPorts/Nix users work from Finder, restricted mode included; every child (Mix, tests, IEx, Run, Expert) inherits it | No warning in the common case | Something only a shell rc sets (a custom `PATH` entry, `MIX_HOME`) still needs the login-shell fallback |
| D. C, plus version-manager shim directories (`~/.asdf/shims`, mise shims) | Same as C | — | — | A shim on `PATH` hides which version runs; declarations already pick the manager and its real install (ADR 0051 D2, D5) |

## Decision
Option C.
- `ide_mix::launch_env` is the resolver. `macos(env, fs)` is pure: the file system comes in
  through a trait, so it is tested on Linux. It returns `Fixups { path, added, lc_ctype }`.
  `for_current_process()` computes them on macOS and returns nothing on other systems.
- Candidates, in order, each added only if it is an existing directory not already on
  `PATH`: `/etc/paths`, `/etc/paths.d/*`, `/opt/homebrew/{bin,sbin}`,
  `/usr/local/{bin,sbin}`, `/opt/local/{bin,sbin}`, the four Nix profiles, `~/.local/bin`.
- **Appended after the inherited entries**, never before. A terminal launch already has
  them, so nothing changes. If the user's own `PATH` picks a different Elixir, it still
  wins.
- `LC_CTYPE=en_US.UTF-8` only when `LC_ALL`, `LC_CTYPE` and `LANG` are all unset or empty
  (the value ide-lsp gives Expert on macOS). A locale the user set is never overridden, and
  messages, collation and number formats stay theirs.
- ide-ui's `main` applies the fix-ups to its own environment before any thread exists, and
  logs what it added. Every process Iridis starts then inherits them, and
  `HostEnv::current()` sees them, so resolution and its provenance stay as in ADR 0051.
- The login-shell fallback (ADR 0051 D6) stays as the last layer, unchanged.

## Reasoning
1. **Performance.** Microseconds of file checks instead of a shell start. The common case
   (Homebrew, no version manager) no longer starts a login shell on every trusted
   resolution.
2. **Developer experience.** A Finder launch behaves like a terminal launch for the
   standard installs, before trust too (files only, so G9 holds). One place sets the
   environment for every child, which is what C-14 asks for.
3. **UI polish.** No warning about a correct setup.

## Consequences
- C-14 builds on this. It can add the official installer's directory
  (`~/.elixir-install/installs/…`, which is versioned, so choosing one means choosing a
  version) and IDE-installed toolchains as further layers in `launch_env` or in resolution,
  and show `Fixups::added` in the doctor view.
- Not covered: entries only a user's rc file adds, and variables other than `PATH` and the
  locale (`MIX_HOME`, `HEX_*`, proxies). The login-shell fallback finds the first for
  trusted projects. The second needs C-14's doctor or a setting.
- Verifiable only on a Mac: a Finder launch's log line ("launch environment: appended to
  PATH …"), and the status bar showing Homebrew's Elixir in restricted mode.

## How to overrule
To use the login shell at every launch (B), call `toolchain::resolve` with
`LoginShell::Compare`, or capture `$SHELL -l -i -c env` at startup and feed it to
`HostEnv::from_vars`. To stop touching the environment, drop the loop in `main`; resolution
then behaves as before.
