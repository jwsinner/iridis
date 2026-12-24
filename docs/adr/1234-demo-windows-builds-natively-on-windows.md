# 1234 — On Windows, `demo windows` is a native MSVC build that checks its prerequisites first

**Status:** accepted. Amended by ADR 1238 (Preview installs, GNU and ARM64 hosts, when the Build Tools help shows) and ADR 1236 (the privacy scan's Windows user name and home forms).
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket WX-01, under spec §13.0 (founder decision: the person building the zip will most likely have cloned the public repo onto Windows) · **Tickets:** WX-01 · **Related:** ADRs 0280, 0281, 1211, 1233

## Context
The repo is public. Someone who builds the Windows zip has most likely cloned it onto a
Windows PC, where `fxc.exe` exists and no cross-compiler is needed. Until now,
`demo windows` only cross-built: Docker, cargo-xwin, `GPUI_SHADERS_DIR`. On Windows that
fails, or needs tools that serve no purpose there. The founder asked for one command
there too, with clear messages when something is missing. Nobody on the team has a
Windows machine to try it on, so it must be right from the code and the docs. The
founder runs it first.

## Research
- **What the build needs.** `gpui_renderer_d3d11`'s build script compiles `shaders.hlsl`
  with fxc. It finds fxc through `find_msvc_tools::find_windows_sdk` (registry
  `HKLM\SOFTWARE\Microsoft\Windows Kits\Installed Roots\KitsRoot10`, then
  `bin\<version>\x64\fxc.exe`), or takes `GPUI_FXC_PATH`. `cc` and rustc find the MSVC
  compiler and linker on `PATH` (a Developer prompt) or through the Visual Studio setup
  API (`vswhere.exe` gives the same answer). `embed-resource` needs `rc.exe` from the
  SDK. No crate in ide-ui's Windows graph needs cmake, nasm or Perl (`cargo tree -i`):
  `ring` uses pregenerated assembly on x86-64 MSVC.
- **One package.** Visual Studio Build Tools 2022 with the `VCTools` workload
  ("Desktop development with C++") installs MSVC and the Windows 11 SDK, and can be
  installed with one `winget` line. rustup's own Windows installer offers the same
  workload.
- **Limits of a check in xtask.** `cargo xtask` is itself a Rust binary. With no MSVC
  linker or SDK libraries, it can't be linked, and rustc's own message
  (`linker 'link.exe' not found`, naming Build Tools) is what the user sees. The xtask
  check covers the other cases: a GNU host toolchain, a Visual Studio without C++, an
  SDK without fxc, a bad `GPUI_FXC_PATH`, or no MSVC target.
- **Paths.** On Windows, cargo and rustup take the user folder from the profile
  (`USERPROFILE`), not `HOME`, which Git Bash sets in its own form. `--remap-path-prefix`
  is applied to the prefix as rustc sees it, so the pairs are built from `USERPROFILE`,
  `CARGO_HOME`, `RUSTUP_HOME`, the repo and the target dir. They are passed through
  `CARGO_ENCODED_RUSTFLAGS`, split by 0x1f, so `C:\Users\First Last` stays one argument.
  rustc passes `/PDBALTPATH:%_PDB%` to link.exe, so the exe names only `iridis.pdb` (the
  cross-built exe shows the same). MSVC's `cl.exe` has no documented `__FILE__` prefix
  map. clang-cl has `/pathmap`, but cl does not, so C paths can't be remapped natively.
  MSVC's `assert` stores `__FILE__` as UTF-16.
- **Checkouts.** Git for Windows defaults to `core.autocrlf=true`. `fixtures/` is
  `* -text`, and so is the shader folder (ADR 1233). The README's CRLF conversion is
  idempotent, and the dirty check is `git status`, which applies the same conversion.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Native `cargo build --release --target x86_64-pc-windows-msvc` with fxc from the SDK; check rustup, MSVC and fxc first and name what is missing** | fxc `/O3` on the builder's machine, as `demo.yml` did | One package (Build Tools) and one command; nothing to download | Same as the published builds | Untested until the founder runs it |
| B. Docker on Windows running the Linux cross-build | Same bytes | Docker Desktop, WSL 2 and a 1.2 GB image on the PC | Same | Docker Desktop's licence for companies |
| C. cargo-xwin on Windows with the committed shaders | Same bytes | cargo-xwin and LLVM on Windows, where MSVC is the natural toolchain | Same | A second toolchain to support |
| D. Leave Windows users to run cargo by hand | Same | Notices, README, sample project and checks done by hand | Same | Zips that differ from the documented layout |

## Decision
Option A, in `xtask/src/demo/msvc.rs`, chosen when `demo windows` runs on Windows.
- **Prerequisites** (`check_prerequisites`), all collected into one error with the
  `winget` line:
  - `rustup target list --installed` must include `x86_64-pc-windows-msvc`. If it
    doesn't, `rustup target add` runs and says so.
  - MSVC is either `cl.exe` and `link.exe` on `PATH`, or `vswhere -latest -requires
    Microsoft.VisualStudio.Component.VC.Tools.x86.x64` and an x64 `link.exe` under
    `VC\Tools\MSVC\<newest>\bin\Host{x64,ARM64,x86}\x64`.
  - fxc is `GPUI_FXC_PATH` if set (it must exist). Otherwise it is the newest
    `bin\<10.x>\x64\fxc.exe` under `KitsRoot10` (`reg query`, 64- and 32-bit views), or
    `%ProgramFiles(x86)%\Windows Kits\10`. The build gets it as `GPUI_FXC_PATH`, so gpui
    uses the fxc that was checked.
- **Build:** `cargo build --release --locked --target x86_64-pc-windows-msvc -p ide-ui`.
  The target dir defaults to `target`, the exe is
  `target\x86_64-pc-windows-msvc\release\iridis.exe`. The build gets the ADR 1211
  remap pairs and `IRIDIS_COMMIT`. `GPUI_SHADERS_DIR` is removed from its environment.
  `--image`, `--host` and `--shaders-from` are refused on Windows.
- **Checks:** the same exe checks as the cross-build. The shaders the build compiled
  must map onto the 16 names of the table, and a difference from the committed files is
  a warning (`ShaderRule::Compiled`). The renderer pin guard runs as on Linux.
- **Privacy scan** (also on Linux and macOS): the identity is `USERPROFILE` and
  `USERNAME` on Windows. The home folder and user name are searched as UTF-8 and UTF-16LE.
  A Windows home is also searched with `/` separators and without case. Common account
  names (`Owner`, `Administrator`, `Guest`, …) are not searched as words. It stays a
  warning on Windows: C paths can't be remapped there.

## Reasoning
1. **Performance.** The exe is built by the same compiler, linker and fxc as the CI build
   was. The checks take well under a second on a 60 MB exe.
2. **Developer experience.** On Windows it is one free package and one command, with
   every missing piece named before a long build starts. The same command works on
   Linux.
3. **UI polish.** Same shaders and manifest as the published builds.

## Tests
`demo::msvc::tests` (registry output with spaces, vswhere output, the newest SDK with an
x64 fxc in numeric order, the newest MSVC with an x64 linker including ARM64 hosts,
`PATH` lookup with spaces, help text and report). `demo::tests`: `home_is_the_user_profile_on_windows`,
`remap_flags_keep_a_path_with_spaces_whole`, `crlf_leaves_a_windows_checkout_alone`.
`linux::tests`: `private_traces_find_a_windows_profile_in_any_case_separator_and_utf16`,
`identity_is_userprofile_and_username_on_windows`. `cargo xwin clippy -p xtask --target
x86_64-pc-windows-msvc --all-targets -D warnings` is clean. The founder's run on Windows
is the check that matters (README-windows.md, "Build the zip on your PC").

## How to overrule
On Windows, run the Linux cross-build in WSL instead (`cargo xtask demo windows` there uses
Docker as on Linux). Or build by hand with `cargo build --release -p ide-ui` and use
`cargo xtask demo check <exe>`.
