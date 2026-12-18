# 0380 — The toolchain installer is a Rust crate (`ide-toolchain`) that reimplements the official installer's layout, not a wrapper around its scripts

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14

## Context
The founder asked that Iridis check whether Elixir and Erlang/OTP are available and, if
not, install them and do the PATH work for every process it starts (C-14). Installing them
by hand is a common first-hour failure: version managers that compile OTP from source
(asdf and mise with the default `kerl` backend take 10–30 minutes and need a C toolchain,
OpenSSL headers and ncurses), Homebrew pairs that do not match a project's versions, and
GUI apps that do not see the shell's `PATH` (ADR 0370).

The Elixir team publishes an official installer (elixir-lang.org/install, 2024) that
downloads **prebuilt** OTP and Elixir into `~/.elixir-install`: `install.sh` (macOS,
Linux) and `install.bat` (Windows). The installer core needs: a catalog of versions and
download URLs per platform, checksums, a downloader that verifies while streaming, archive
extraction, OTP's Linux configure step, an atomic commit with rollback, and a post-install
check. It must run off the UI thread, report progress, and cancel cleanly.

## Research
- **`install.sh`** (read 2026-12-18): `sh install.sh elixir@1.20.5 otp@29.2`. Root
  `$HOME/.elixir-install`, installs in `installs/otp/<v>` and `installs/elixir/<v>-otp-<M>`,
  downloads into `$root/tmp`. Linux: `builds.hex.pm/builds/otp/<amd64|arm64>/ubuntu-<20.04|
  22.04|24.04>/OTP-<v>.tar.gz`, picked from `/etc/os-release`, Ubuntu only (other distros
  get "not supported"); extracts with `--strip-components 1`, then runs `./Install -sasl
  $PWD`. macOS: `github.com/erlef/otp_builds/releases/download/OTP-<v>/otp-<aarch64|
  x86_64>-apple-darwin.tar.gz`, no strip, no `Install`. **It verifies no checksum.** It
  prints the `export PATH=…` line for the user to add.
- **`install.bat`**: PowerShell downloads `github.com/erlang/otp/releases/download/OTP-<v>/
  otp_win64_<v>.zip` and the Elixir zip, extracts with `Expand-Archive`, and runs
  `vc_redist.exe /quiet /norestart` when `vcruntime140.dll` is missing (that needs
  administrator rights). No checksum either.
- Elixir is one zip for all platforms: `github.com/elixir-lang/elixir/releases/download/
  v<v>/elixir-otp-<M>.zip`.
- **Calling the scripts** from the IDE: needs `sh`/`curl`/`unzip` (Linux, macOS) or
  PowerShell (Windows), gives no structured progress, cannot be cancelled without killing
  a process tree mid-extract (leaving half a tree in the final directory, because the
  script extracts in place), and verifies nothing. A Windows run may raise a UAC prompt
  for the VC++ runtime.
- **asdf / mise as the backend**: their Erlang plugins build OTP from source with `kerl`
  by default. Making a version manager a prerequisite moves the problem rather than
  solving it; Iridis still uses one when the project or user already has it (ADR 0051).
- **Crates**: `ureq` 3.6 (already used for Expert, ADR 0081, same TLS split), `sha2`
  (in the tree), `flate2` (rust backend) + `tar` 0.4, `zip` 9 with only `deflate-flate2`.
  All MIT or Apache-2.0; `cargo deny check` passes.

## Alternatives
- **A. Rust installer that writes the official layout** (chosen).
- **B. Download and run `install.sh` / `install.bat`.** No verification, no progress, no
  clean cancel, shell and PowerShell dependencies, UAC on Windows.
- **C. Our own layout** (`<data dir>/toolchains/…`). Nothing else would find it, and a
  user who also runs the official installer would get two copies.
- **D. Bundle OTP and Elixir with the app.** Excluded by the brief (downloaded at runtime
  with consent, never bundled); also ~80 MB per platform and a licence-notice burden.

## Decision
A new crate `crates/ide-toolchain` (not hot):
- `catalog` (URLs per platform and pinned SHA-256 digests), `platform` (OS, arch, glibc),
  `request` (version files), `select` (ADR 0383), `net` (`Fetcher` trait; `HttpFetcher` on
  ureq, `FakeFetcher` for tests), `extract` (tar.gz and zip with path checks), `install`
  (plan, run, rollback; ADR 0382), `layout` (the official directory layout and markers),
  `resolve` (ADR 0385), `doctor` (ADR 0384), `profile` (ADR 0386).
- The layout is the official installer's, byte for byte in directory names, so an install
  made by either tool is found and reused by the other.
- Everything blocking is a plain function: the GUI calls it on a background thread.
- Downloads use a generic User-Agent (`iridis-toolchain/<version>`), no user data.

## Reasoning
Performance: no shell, no PowerShell, extraction streams from the downloaded file. Devx:
one click, progress, a real cancel, nothing half-installed; the official layout means the
official docs' `PATH` lines and the official installer both work with what Iridis
installed. Verification (ADR 0381) is something the scripts do not do at all.

## Consequences
- Iridis must track the official installer's URL scheme; the pinned catalog and the
  gated test `pins_match_publishers` catch drift (run with `IRIDIS_NET_TESTS=1`).
- The VC++ runtime on Windows is not installed silently (it needs administrator rights);
  the install's result says so and links Microsoft's download (ADR 0381).
- Source builds are never offered by default; platforms without prebuilt archives get a
  clear message with the way out (ADR 0381).

## How to overrule
Swap the `install::Installer` body for a call to `install.sh`/`install.bat` with the same
`Plan` arguments; the layout, resolution and doctor stay as they are.
