# 1237 — The Windows cross-build pins what it downloads: the base image by digest, LLVM by version, the MSVC CRT and Windows SDK by version; other hosts are refused

**Status:** accepted. Amends ADR 1233.
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket WX-02, under spec §13.0 · **Tickets:** WX-02 · **Related:** ADRs 0280, 1233

## Context
ADR 1233 made the Linux cross-build of the Windows zip need only Docker and rustup. A
reviewer found that three of its downloads weren't pinned, so a fresh machine could build
a different exe from the same commit:
- `FROM ubuntu:24.04` follows the tag.
- The LLVM 18 apt packages had no versions. ADR 1233 says so.
- cargo-xwin downloads the newest MSVC CRT and Windows SDK in Visual Studio 17's manifest,
  because `XWIN_CRT_VERSION` and `XWIN_SDK_VERSION` were never set. Nothing recorded this.

The reviewer also found that an ARM64 Linux host builds an arm64 image and downloads the
x86_64 cargo-xwin into it, which then fails with an obscure error.

## Research
- **Base image.** `docker image inspect ubuntu:24.04` here: `RepoDigests`
  `ubuntu@sha256:534baea6…30eb55`, an OCI index (`application/vnd.oci.image.index.v1+json`,
  so amd64 and arm64), created 2026-09-18. Its root layer (`ADD file:6c214fc3…`) is the same
  as in `iridis-xwin:spike` (Dec 18) and `iridis-windows-cross:971ab8c4f74a` (WX-01).
  The published zip and WX-01's check build both came from that base. Building with
  `FROM ubuntu:24.04@sha256:534b…` resolves locally, with no pull.
- **LLVM.** `dpkg-query` in both images gives `1:18.1.3-1ubuntu1` for `clang-18`,
  `lld-18`, `llvm-18`, `libllvm18`, `libclang-cpp18`, `libclang1-18`,
  `libclang-common-18-dev`, `llvm-18-linker-tools` and `llvm-18-runtime`. clang compiles
  the exe's C code (tree-sitter and others) as `clang-cl`. The linker is the toolchain's
  `rust-lld`: cargo-xwin links `lld-link` to it in its cache. The other packages
  (`build-essential`, `cmake`, `libc6-dev`: 2.39-0ubuntu8.13 in the spike, 8.14 now) serve
  build scripts that run on Linux. Their own bytes don't reach the exe.
- **CRT and SDK.** This machine's `~/.cache/cargo-xwin/xwin/DONE` (Dec 18, the cache the
  published zip was built with) lists `Microsoft.VC.14.44.17.14.CRT.*` and
  `Win11SDK_10.0.26100_*`. cargo-xwin 0.25.0 takes `XWIN_VERSION` (default `17`),
  `XWIN_CRT_VERSION` and `XWIN_SDK_VERSION` (`cargo-xwin build --help` in the image). Once
  `xwin/DONE` lists the requested architectures, it downloads nothing. A cache of other
  versions is then used as it is, whatever is pinned. Microsoft's manifest gives no
  checksums to pin, so a version is the finest pin there is.
- **A fresh download with the pins** (into an empty `XWIN_CACHE_DIR` in scratch, 1.2 GB)
  gave the same `DONE` list. It also gave byte-identical `crt/lib/x86_64` (43 files),
  `sdk/lib/um/x86_64` (482), `sdk/lib/ucrt/x86_64` (6), `crt/include` (314) and
  `sdk/include` (4,781) as the Dec 18 cache (SHA-256 of every file).
- **ARM64.** Whether cargo-xwin 0.25.0 publishes an aarch64 Linux binary can't be checked
  offline, and no checksum for one was verified. On a Mac, the mounted rustup toolchains
  are Mach-O, which can't run in a Linux container whatever the image.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Pin the base by its index digest and the LLVM packages by version (one `ARG`). Pass `XWIN_VERSION=17`, `XWIN_CRT_VERSION=14.44.17.14` and `XWIN_SDK_VERSION=10.0.26100`. Refuse a cache whose `DONE` names other versions. Refuse non-Linux and (with the default image) non-x86_64 hosts before starting** | No change; the first image build is the same 1–2 min | Same command; a stale cache or an unsupported host gets a clear message | Same exe | A pinned apt version dropped from the archive stops the image build |
| B. Use Ubuntu's snapshot archive (`apt-get update --snapshot <date>`) | Same | Same | Same | The whole archive pinned, but snapshot.ubuntu.com becomes a dependency |
| C. Record versions in the build log only | Same | Same | Same | Drift is noticed only afterwards |
| D. Download the aarch64 cargo-xwin by `uname -m` | Same | ARM64 Linux works | Same | An unverified binary and checksum |

## Decision
Option A.
- `xtask/docker/windows-cross.Dockerfile`:
  - `FROM ubuntu:24.04@sha256:534baea6a22c03a63003dbc8dbe78fe34bc0d7e595d9a9dc9834884ff530eb55`.
  - `ARG LLVM=1:18.1.3-1ubuntu1`, and the nine LLVM packages are installed as `<pkg>=$LLVM`.
  - A first step fails with a plain message unless `uname -m` is `x86_64`.
  - The new image tag is `iridis-windows-cross:697064e6e37b`.
- `xtask/src/demo/mod.rs`:
  - `XWIN_PINS` reach cargo-xwin in Docker and with `--host`.
  - `check_xwin_cache` reads `$XWIN_CACHE_DIR/xwin/DONE`. If that file names another CRT
    or SDK, or none, the build stops and says to use an empty `XWIN_CACHE_DIR` or move
    the folder aside. The pins are printed before the build.
  - `check_cross_host` refuses a non-Linux host in Docker mode, and a non-x86_64 host with
    the default image. `--image` (an image with its own cargo-xwin) and `--host` still work.

## Reasoning
1. **Performance.** No change to the build or the exe.
2. **Developer experience.** A fresh machine now gets the same compiler and libraries as
   the published zip, and anything that would change them stops the build with the fix.
   The pins change only by editing the Dockerfile or `XWIN_PINS`, with this ADR.

## Tests
`demo::tests::the_cross_build_image_pins_its_base_and_compiler` (on main: "base not pinned
by digest"), `a_cargo_xwin_cache_of_other_versions_is_refused`,
`the_docker_cross_build_refuses_hosts_it_cannot_run_on`, and
`the_cross_build_image_is_tagged_by_its_dockerfile`, updated. On the real build:
progress entry 2026-12-24, WX-02. That was a full `demo windows` with the new image and
a fresh pinned CRT/SDK download, checked against the published exe.

## Consequences
- When Microsoft's manifest stops listing CRT 14.44.17.14 or SDK 10.0.26100, a fresh
  download fails. Move the pins, and the published zip changes with them.
- ARM64 Linux needs `--host` or its own image. ARM64 Windows and Macs build natively or
  on Windows (ADR 1234).

## How to overrule
Edit `XWIN_PINS` and the Dockerfile's `FROM`/`ARG LLVM`, or delete `check_xwin_cache` to
let cargo-xwin use whatever cache it finds.
