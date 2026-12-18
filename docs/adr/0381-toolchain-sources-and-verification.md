# 0381 — Toolchain sources per OS, SHA-256 verified before extraction: pinned in Iridis for the tested pairs, the publisher's own list otherwise

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14

## Context
ADR 0380 decides to download prebuilt OTP and Elixir. This ADR fixes where from, for each
OS and architecture, and how each archive is verified, since the official installer
verifies nothing.

## Research (2026-12-18)
- **Linux OTP: builds.hex.pm** (Hex team, used by the official installer, setup-beam and
  mise's precompiled mode). `builds/otp/<amd64|arm64>/ubuntu-<release>/OTP-<v>.tar.gz` for
  ubuntu-20.04, 22.04, 24.04 and 26.04. There are no Debian, Fedora or Alpine lines. Each
  line has `builds.txt`, one row per build: `<ref> <commit> <date> <sha256>`; the 4th
  column is present on newer rows. OTP 29.2 is not built for 20.04.
- **Which Ubuntu line runs where** (measured, `objdump -T` on the 29.2 builds): the
  ubuntu-24.04 build needs `GLIBC_2.38`, ubuntu-22.04 needs `GLIBC_2.34`, ubuntu-20.04
  needs `GLIBC_2.31`. Shared libraries needed: `libtinfo.so.6`, `libz.so.1`,
  `libstdc++.so.6`, `libcrypto.so.3` (OpenSSL 3; 20.04 builds use 1.1), plus wxWidgets for
  `observer` only. So glibc, not the distro name, decides: Debian 13 (glibc 2.41) runs the
  24.04 build; Debian 12 (2.36) and RHEL 9 (2.34) the 22.04 build. Checked at runtime:
  Ubuntu 24.04 host and a Debian 13 container (`python:3.12-slim`) both installed and ran
  `mix test` on the library fixture.
- **musl** (Alpine): no prebuilt OTP anywhere official. Source build only.
- **macOS OTP: erlef/otp_builds** (Erlang Ecosystem Foundation; the official installer's
  source). `releases/download/OTP-<v>/otp-<aarch64|x86_64>-apple-darwin.tar.gz`; checksums
  in `builds/<target>.csv`, sha256 in the 4th field. The repository also publishes
  sigstore attestation bundles.
- **Windows OTP: erlang/otp releases** `otp_win64_<v>.zip` (what `install.bat` uses). The
  release's `SHA256.txt` covers source tarballs but not the Windows zip; GitHub's release
  API returns a `digest` (`sha256:…`) per asset (since June 2025), computed by GitHub at
  upload.
- **Elixir: elixir-lang/elixir releases** `elixir-otp-<M>.zip`, each with a
  `<asset>.sha256sum` sidecar; the same digests are in builds.hex.pm's Elixir
  `builds.txt`. The zip name's OTP major is the newest the Elixir minor is built for
  (1.17/1.18 → 27, 1.19 → 28, 1.20 → 29; ADR 0383).
- **Windows VC++ runtime**: OTP's Windows build needs `vcruntime140.dll`. `install.bat`
  runs `vc_redist.exe /quiet`, which needs administrator rights (a UAC prompt).

## Alternatives
- **A. Pinned digests for the tested pairs, publisher lists for anything else**
  (chosen).
- **B. Publisher lists only.** One more request per install and trust in a list fetched
  over the same channel as the archive (still catches corruption and CDN mixups, not a
  compromised publisher).
- **C. Sigstore verification.** Strongest, but only erlef/otp_builds and recent Elixir
  releases publish bundles, and a sigstore client (TUF root, Rekor) is a large dependency.
  Deferred.
- **D. No verification** (the official scripts). Rejected.

## Decision
- **Sources**: Linux OTP from builds.hex.pm (Ubuntu build lines chosen by glibc: the
  newest line whose glibc requirement the host meets, 24.04 → 22.04 → 20.04); macOS OTP
  from erlef/otp_builds; Windows OTP from erlang/otp releases; Elixir from
  elixir-lang/elixir releases. HTTPS only, same TLS stack as ADR 0081.
- **Pinned digests** (`catalog::PINNED`, 27 entries) for every archive of the ADR 0050
  window's tested pairs: OTP 29.2, 28.5.0.10 and 27.3.4.21 for Linux amd64/arm64 ×
  ubuntu-24.04/22.04, macOS aarch64/x86_64 and Windows; Elixir 1.20.5 (otp-29/28/27) and
  1.19.7 (otp-28/27/26). Digests were copied from the publishers' lists and checked by the
  gated test `pins_match_publishers` (27 of 27 match).
- **Anything else** (a project asking for OTP 26.2.5, say) is verified against the
  publisher's own list, fetched just before the download: builds.txt, the erlef CSV, the
  GitHub asset digest, or the Elixir sidecar. **No digest, no install**: the install
  stops before downloading with "Nothing was installed" (Linux first tries the next
  older build line that has one).
- The digest is checked while streaming into a `.part` file; extraction never starts on a
  mismatch, and the `.part` file is deleted. The marker records how each archive was
  verified (`pinned`, or the list's URL), shown after the install.
- **Not supported, with the way out**: musl ("`apk add erlang elixir`, or a glibc-based
  system"), glibc older than 2.31 or unknown ("your package manager"), other
  architectures. The doctor shows the
  message; the Install button is disabled.
- **Windows VC++ runtime**: not installed silently (it needs administrator rights). When
  `%SystemRoot%\System32\vcruntime140.dll` is missing, the install keeps the verified
  files, skips the start check and the Hex step (both need a working `erl`), and its
  result says to run the `vc_redist.exe` shipped inside the OTP directory once, then
  reopen the project. Rolling back an 80 MB verified download for a one-time runtime
  install would only make the user download it again.

## Reasoning
Pins cost nothing at install time and cover what almost every user installs (the
default pair). Publisher lists keep any version installable without a new Iridis
release. glibc-based selection extends support from "Ubuntu only" to every mainstream
glibc distro with one rule.

## Consequences
- A new tested pair needs new pins (the gated test prints mismatches); until then it is
  installed with list verification, not refused.
- Distros without OpenSSL 3 (`libcrypto.so.3`) or `libtinfo.so.6` fail the check step;
  the error names the missing libraries (`platform::missing_linux_libs`) and the
  package to install. Nothing stays installed.
- Sigstore can be added as a second check later without changing the layout.

## How to overrule
To require pins only, make `install::expected` return `NoChecksum` when `pinned_sha256` is
`None`. To add a source, extend `catalog::otp_artifact`.
