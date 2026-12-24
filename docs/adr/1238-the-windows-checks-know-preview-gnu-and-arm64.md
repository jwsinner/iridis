# 1238 — The native Windows checks count Preview installs, refuse a GNU Rust host, check ARM64 build-script tools, and give the Build Tools help only when it applies

**Status:** accepted. Amends ADR 1234.
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket WX-02, under spec §13.0 · **Tickets:** WX-02 · **Related:** ADR 1234

## Context
A reviewer found four faults in `xtask/src/demo/msvc.rs` (ADR 1234), the checks before a
native `demo windows` build:
1. `vswhere` ran without `-prerelease`. A machine with only Visual Studio Preview was told
   "Visual Studio is installed, but without the C++ build tools". The same text appeared
   when vswhere listed no installation at all.
2. ADR 1234 says the check covers a GNU host toolchain, but `check_prerequisites` never
   looked. With `x86_64-pc-windows-gnu` as rustup's default host, the build scripts are
   built for MinGW. The checks passed and the build failed later.
3. On an ARM64 PC only x64-targeting tools were checked. An ARM64 Rust toolchain
   (`aarch64-pc-windows-msvc`, rustup's default there) builds the build scripts for ARM64,
   so it needs MSVC's ARM64-targeting linker as well.
4. The Build Tools text (the `winget` line) followed every failure, even when only rustup
   was missing.

Nobody on the team has a Windows machine. These are checked with fake inputs, and on
the founder's PC (README-windows.md).

## Research
- **vswhere:** `-prerelease` adds Preview installs to what `-latest` picks from. Running
  vswhere without `-requires` lists installations of any kind. Comparing the two answers
  tells "nothing installed" from "installed without C++".
- **Host triple:** `rustc -vV`, run in the repository (so it is the pinned toolchain),
  prints `host: <triple>`. `rustup set default-host x86_64-pc-windows-msvc` switches the
  host. rust-toolchain.toml then installs the pinned Rust for it on the next cargo call.
- **ARM64:** with an ARM64 host, cc and rustc find the build scripts' compiler and linker
  through the Visual Studio setup API for the host target. A Developer prompt's `PATH` for
  x64 doesn't help them. The ARM64 tools are the
  `Microsoft.VisualStudio.Component.VC.Tools.ARM64` component ("MSVC v143 - VS 2022 C++
  ARM64/ARM64EC build tools"), and they live in
  `VC\Tools\MSVC\<v>\bin\HostARM64\arm64\link.exe`. An ARM64 PC also runs the
  `Hostx64`/`Hostx86` tools under emulation. The x64 Rust toolchain also works on an
  ARM64 PC, emulated, with x64 tools only.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Check each case and name its own fix: `-prerelease`; a second vswhere query; `rustc -vV` host (GNU and 32-bit refused, ARM64 needs the ARM64 linker); the Build Tools text only when Build Tools fixes a listed problem** | Two more short processes before a long build | Each message says what to do | — | ARM64 and Preview are untested on real machines |
| B. Say ARM64 is unsupported | Same | An ARM64 user gets no path, though the x64 toolchain or the ARM64 tools work | — | — |
| C. Leave the GNU host to fail in the build | Same | A long build ends in a MinGW link error | — | — |

## Decision
Option A, in `msvc.rs`, built from pure functions that the tests drive with fake inputs:
- `vswhere_args(requires)`: `-latest -prerelease -products * [-requires X] -property
  installationPath -utf8`. `find_msvc` asks for an installation with the x64 C++ tools,
  and if there is none, for any installation.
- `choose_msvc(on_path, vs, arm64_host, link)`:
  - A Developer prompt's `cl.exe`/`link.exe` is enough on an x64 host.
  - An installation without C++ gets "is installed without the C++ build tools: add them
    in the Visual Studio Installer".
  - No installation gets "no Visual Studio or Build Tools installation found".
  - On an ARM64 host, the installation must also have an ARM64-targeting `link.exe`
    (`find_msvc_link(install, "arm64")`), whatever `PATH` holds. Otherwise the message
    names the component and the alternative (`rustup set default-host
    x86_64-pc-windows-msvc`).
- `rust_host`: `x86_64-pc-windows-msvc` passes, `aarch64-pc-windows-msvc` passes and needs
  the ARM64 tools. `*-windows-gnu*` is refused with the `rustup set default-host` line, and
  so is any other host. The host is checked before `rustup target add`, so a GNU toolchain
  doesn't download the MSVC standard library for nothing.
- `verdict`: each problem carries whether Build Tools fixes it. `BUILD_TOOLS_HELP` follows
  only if one does.

## Reasoning
1. **Performance.** Two `rustc`/`vswhere` calls of a few milliseconds before a build of
   several minutes.
2. **Developer experience.** Every case the reviewer found now ends with the right fix
   before the build starts, not after it.

## Tests
`demo::msvc::tests`: `vswhere_counts_preview_installations`,
`no_visual_studio_and_one_without_cpp_are_told_apart`,
`the_rust_host_must_be_msvc_and_an_arm64_one_needs_the_arm64_tools` and
`the_build_tools_help_follows_only_a_build_tools_problem`. To show they fail on main, each
change was put back to main's behaviour in turn: no `-prerelease`, main's single message,
GNU accepted, no ARM64 check, help always appended. Each run failed the test named for
that change. The full set passes. `cargo xwin clippy --target x86_64-pc-windows-msvc -p
xtask --all-targets -D warnings` is clean. The founder's steps are in README-windows.md,
"Build the zip on your PC".

## How to overrule
Drop `-prerelease` from `vswhere_args`, or allow a host in `rust_host`.
