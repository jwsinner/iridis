# 1213 — The Linux package is tested by installing it as a normal user in fresh distribution containers

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket LX-01, under spec §13.0 · **Tickets:** LX-01 · **Related:** ADRs 0374 (`--smoke` on the Mac), 1210–1212

## Context
The install script's promises (the right command when libraries are missing, nothing
written then, an exact uninstall, upgrades in place) only hold if they are tried on the
distributions testers use, starting from nothing. A developer's machine already has every
library, so it proves none of them.

## Research
- Docker's official `ubuntu:22.04`, `ubuntu:24.04`, `debian:12`, `fedora:latest` and
  `archlinux:latest` images have none of the X11, xkbcommon, Wayland or Vulkan libraries.
  They are as bare as a tester's system can be. The minimal images may lack `tar`,
  `gzip`, `find` or `desktop-file-utils`. Those are installed first, as on any desktop.
- `docker exec --user 1000:1000 -e HOME=…` runs steps as a non-root user without `su` or
  `sudo` in the image. A line appended to `/etc/passwd` gives the user a home folder.
- Rendering: Xvfb with Mesa's software Vulkan (lavapipe), as in the perf runs
  (`iridis-linux-run:spike`). `IRIDIS_TRACE_EXIT_AFTER=editor.file_visible` makes the app
  quit once the file is on screen, with the trace as proof (the macOS `--smoke` uses the
  same mechanism).
- **A black window under older Mesa.** The window maps with the right class on every
  distribution, and the app reaches `editor.file_visible` there too. But a screenshot of
  Xvfb's screen (or of the window) is all black on Ubuntu 22.04 (Mesa 23.2.1) and Debian
  12 (Mesa 22.3.6). It has the full UI on Ubuntu 24.04 (Mesa 25.2), Fedora (26.3) and
  Arch (26.3). Mesa's `MESA_VK_WSI_DEBUG=noshm` or `sw` change nothing. The window is a
  32-bit (ARGB) X11 window. A tester on a real GPU uses a different present path, but
  one in a VM without 3D acceleration (lavapipe on a real X server) may see the same.
  This is outside Iridis's code (GPUI's renderer and Mesa), so it is recorded and
  reported rather than fixed here.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `demo linux --smoke` / `demo linux-smoke`: one fresh container per distribution, every step as a normal user, root only for package installs** | 20–50 s a distribution once the images are pulled (164 s for the first, with pulls) | One command for the lead; failures name the step and show the output | A screenshot per Ubuntu release, Fedora and Arch | Needs network for distribution packages |
| B. VMs with real desktops | Minutes each | Images to maintain; not scriptable here | Real desktop integration | — |
| C. Unit tests of the shell script with fakes | Fast | Doesn't prove the package names or the libraries | — | Fakes drift from the distributions |

## Decision
Option A. For each distribution (`--distros`, default `ubuntu-22.04,ubuntu-24.04,debian-12,fedora`;
`arch` on request), in a container `lx-smoke-<distro>-<pid>`, removed afterwards even on
failure:
1. Root: package lists, `tar`/`gzip`/`find` if missing (`desktop-file-utils` on 22.04,
   so `install.sh` runs `update-desktop-database`). A user `lx` (uid 1000) is created,
   with home `/home/lx`, or `/home/lx user` on Debian 12 to test the scripts' quoting.
   The user extracts the archive into the home folder.
2. **No libraries:** `install.sh` must exit non-zero, print a `sudo <manager> …` line for
   the distribution's manager (apt, apt, apt, dnf, pacman), and leave the home folder's
   file list unchanged.
3. Root installs **exactly the printed packages** (apt with `--no-install-recommends`).
   `install.sh` must then succeed. The test checks the two links, the `current` version,
   the launcher entry's `Exec`, `StartupWMClass` and version
   (`desktop-file-validate` where installed), the `PATH` note (`~/.local/bin` is not on
   the test's `PATH`), and that the Vulkan warning appears exactly when no ICD file
   exists.
4. The same package again ("already installed"). A copy with `VERSION` + `-next`:
   `current` moves to it and only one version folder remains. Then the original again.
5. Root installs Xvfb, Mesa's Vulkan drivers and a font (plus `xwininfo` and ImageMagick
   on the distributions with a window check). `iridis` **from `~/.local/bin`** opens
   `sample_project` and `lib/sample_bank.ex` and must exit 0 with `editor.file_visible`
   in its trace. The report gives `ui.first_frame`, `editor.file_visible` and the renderer.
6. **Window check** (Ubuntu 22.04 and 24.04, Debian 12, Fedora, Arch): `xwininfo -tree`
   must show the class `("dev.iridis.Iridis" "dev.iridis.Iridis")`, and a screenshot is
   saved as `lx-<distro>.png`. Its mean grey must be above 0.02 (the dark theme is about
   0.09) on 24.04, Fedora and Arch. On 22.04 and Debian 12 a black screenshot is reported
   with this ADR's number, not failed.
7. `uninstall.sh` must succeed and print what it kept. The home folder's file list must
   then equal the one before installing, apart from `~/.local/state/iridis` (which must
   exist), `~/.cache`, and the parents `~/.local` and `~/.local/state`. No other path may
   contain "iridis".

The results go to stdout and the `.build.txt`. `docs/demo/img/lx-ubuntu-24.04.png` is the
24.04 run's screenshot.

## Reasoning
1. **Performance.** The run records first-frame and file-visible times on five software
   renderers (about 90–180 ms under load). These are not budget numbers: the software
   renderer, the shared host and the container differ from a tester's machine.
2. **Developer experience.** The lead can rerun any distribution in a minute. Package
   names are proven by installing them, not by reading lists.
3. **UI polish.** The screenshots show the real window on three distributions, and the
   black-window finding is recorded where testers can find it (README-linux.md).

## Results (2026-12-24)
All five passed, with the package of this ticket's commit: the right command and nothing
written without libraries; installed with exactly those packages; reinstall, upgrade and
back; started from `~/.local/bin` and showed the file (first frame 92–178 ms); class
`dev.iridis.Iridis` on all five; screenshots drawn on 24.04, Fedora and Arch, black on
22.04 and Debian 12; uninstall left only the data folder and caches.
