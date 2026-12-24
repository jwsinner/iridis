# 1210 — The Linux package is a `.tar.gz` with a per-user install script, built on Ubuntu 22.04 (glibc 2.35)

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** the lead (format, baseline, image pulls), recorded by the implementing agent for ticket LX-01, under spec §13.0 · **Tickets:** LX-01 · **Related:** ADRs 0280 (Windows demo), 0374 (macOS demo), 1185 (a git Iridis cannot see), 1211–1213

## Context
The founder wants Linux installation to be "stupid easy" for alpha testers. Until now a
tester had to install a dozen `-dev` packages and rustup, then build for minutes. Windows
and macOS have one-command package builds (`demo windows`, `demo macos`); Linux had none.

Goal: a tester downloads one file and runs

```sh
tar xzf Iridis-demo-linux-x86_64.tar.gz && ./Iridis-demo-linux-x86_64/install.sh
```

and Iridis is in their app menu and on their `PATH`.

## Research
- **What the binary needs at run time** (release build, checked with `objdump -p` and the
  new ELF reader): `NEEDED` is only `libxcb.so.1`, `libxkbcommon.so.0`,
  `libxkbcommon-x11.so.0`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6` and
  `ld-linux-x86-64.so.2`. Vulkan (`libvulkan.so.1`, through `ash`), Wayland
  (`libwayland-client.so.0`, `wayland-backend`'s `dlopen` feature) and EGL (the GL
  fallback) are loaded with `dlopen`. Fonts are read without fontconfig or FreeType
  libraries at run time, and the TLS stack is rustls, so OpenSSL and zstd are not linked.
  That short list makes a plain binary practical.
- **glibc.** A binary runs on the glibc it was linked against and every newer one. Ubuntu
  22.04 has 2.35, Debian 12 2.36, Fedora 36 2.35, RHEL 9 2.34. A build on the host's
  Ubuntu 24.04 references `GLIBC_2.39` symbols (Rust's standard library asks for
  `pidfd_spawnp` and `pidfd_getpid`). Built in `ubuntu:22.04` it needs 2.35 at most.
- **AppImage** needs FUSE 2 (`libfuse.so.2`) to mount itself, which Ubuntu 22.04 and later
  don't install by default (`--appimage-extract-and-run` is the workaround testers would
  have to learn). The usual practice of bundling libraries next to the binary is wrong
  for graphics: a bundled `libvulkan`/Mesa breaks against the host's GPU driver.
- **Flatpak** runs the app in a sandbox. Iridis must see the user's `mix`, `git`,
  asdf/mise Erlang installs and other processes (ADR 1185's process scan, the debugger,
  the terminal). `flatpak-spawn --host` for every command would be a port of the process
  layer, and the host's toolchains are still outside the sandbox's view of the file system.
- **Snap**: the same confinement problems (classic confinement needs store review), plus
  the store.
- **`.deb`/`.rpm`** need root, one package per family, and repositories for updates. They
  are a good later step (the same binary fits), not the fastest path for an alpha.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `.tar.gz` + `install.sh` into `~/.local`, built in an Ubuntu 22.04 container** | Native binary, host GPU driver | One command, no root, works on every glibc ≥ 2.35 distribution; `cargo xtask demo linux` like the other demos | App menu entry, `iridis` on `PATH` | The script must check libraries itself (ADR 1212) |
| B. AppImage | Same binary | One file, but FUSE 2 is missing on new Ubuntu | Same | Bundled graphics libraries break drivers |
| C. Flatpak | Same | Sandbox hides `mix`, `git`, toolchains, processes | Same | Port of the process layer |
| D. Snap | Same | Store, confinement | Same | As C |
| E. `.deb` and `.rpm` | Same | Root; two formats; no updates without a repository | Same | Later, from the same binary |

## Decision
Option A.
- `cargo xtask demo linux` builds `Iridis-demo-linux-x86_64.tar.gz`, with one top folder
  `Iridis-demo-linux-x86_64/` holding `iridis`, `install.sh`, `uninstall.sh`, `README.md`
  (`docs/demo/README-linux.md`), `THIRD-PARTY-NOTICES.txt`, `VERSION`,
  `share/dev.iridis.Iridis.desktop` and `sample_project/`, plus a `.build.txt` beside it.
- The build runs in `xtask/docker/linux-package.Dockerfile`: `ubuntu:22.04` with
  build-essential, clang, pkg-config, cmake, git and the `-dev` packages GPUI's Linux
  backend links (fontconfig, freetype, xkbcommon, xkbcommon-x11, wayland, x11-xcb, xcb,
  vulkan). `libssl-dev` and `libzstd-dev` from the spike image are left out: nothing links
  them. The image is tagged `iridis-linux-package:<first 12 hex of the Dockerfile's
  SHA-256>` and built when that tag is missing. Rust comes from the host's `~/.cargo` and
  `~/.rustup`, mounted at the same paths, as for the other images.
- **Image pulls.** This ticket may pull `ubuntu:22.04`, `ubuntu:24.04`, `debian:12`,
  `fedora:latest` and `archlinux:latest` from Docker Hub (the lead's decision). The
  install tests (ADR 1213) also download distribution packages from each distribution's
  own mirrors, which is what installing "exactly the printed packages" means. Nothing else
  comes from the network beyond what the build already fetches.
- Later: `.deb`/`.rpm` from the same binary, aarch64, and a signed checksum file.

## Reasoning
1. **Performance.** The same release binary the other platforms ship, using the host's
   own GPU driver.
2. **Developer experience.** Testers type one line and never need root. The lead builds
   with one command, and the checks (ADR 1211) keep the binary portable as dependencies
   change.
3. **UI polish.** Iridis appears in the app menu, and the dock groups its window with
   the entry (ADR 1212).
