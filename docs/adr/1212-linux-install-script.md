# 1212 — `install.sh` installs per user under `~/.local` without sudo, checks libraries first, and `uninstall.sh` removes exactly what it wrote

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket LX-01, under spec §13.0 · **Tickets:** LX-01 · **Related:** ADRs 0374 (sample project beside the app), 1210, 1211, 1213

## Context
ADR 1210 chose a `.tar.gz` with an install script. The script is the whole install
experience. It must work on every glibc distribution, never need root, never touch the
user's data, explain a missing library in one line they can paste, and be undoable.

## Research
- **Places.** `~/.local/bin` is the per-user executable folder of the XDG base directory
  spec and systemd's file-hierarchy. Ubuntu's default `~/.profile` (from the next login)
  and Fedora's default `~/.bashrc` put it on `PATH` when it exists. Launcher entries go in
  `$XDG_DATA_HOME/applications` (default `~/.local/share/applications`). Desktops watch
  that folder, so `update-desktop-database` only refreshes the MIME cache. `~/.local/opt`
  is not standardized but is the usual per-user mirror of `/opt`.
- **Iridis's own data** is in `$XDG_STATE_HOME/iridis` (default `~/.local/state/iridis`:
  settings, logs, sessions, recovery) and `$XDG_CACHE_HOME/iridis` (`paths.rs`,
  `ide_exunit::default_cache_dir`). Iridis uses no `~/.config/iridis` or
  `~/.local/share/iridis`.
- **The sample project.** `paths::startup` opens `sample_project` next to the executable
  before the remembered session (ADR 0374, for the unzipped demos). Installed next to the
  binary, Iridis would open the sample at every launch from the menu and never the
  user's last project. Inside `~/.local/opt` it would also be deleted, with the user's
  edits, at the next upgrade.
- **Window class.** The app passes `app_id: "dev.iridis.Iridis"` to GPUI. GPUI 0.3 sets it
  as the Wayland `xdg_toplevel` app id and as both parts of the X11 `WM_CLASS`
  (`gpui_platform_linux` `set_app_id`, called from `Window::new`). The smoke test reads
  `("dev.iridis.Iridis" "dev.iridis.Iridis")` from the window. A desktop file named
  `dev.iridis.Iridis.desktop` with `StartupWMClass=dev.iridis.Iridis` therefore matches on
  both. GPUI's Wayland client takes `XDG_ACTIVATION_TOKEN`, so `StartupNotify=true` ends
  the launch feedback there; on X11 the WM_CLASS match ends it.
- **Icon.** The repository has no app icon (the Windows exe has none and the macOS bundle
  uses the generic one, ADR 0374), so the entry has no `Icon=` and none is installed. No
  branding was invented.
- **`MimeType`.** An entry that lists `inode/directory` or `text/plain` can be picked as
  the handler for every folder or text file when the user has no default set. Without a
  `MimeType` line, Iridis is still under "Open With Other Application", and `%F` passes
  folders and files.
- **Libraries.** `ldconfig -p` lists the loader's cache with the ABI (`x86-64`) on every
  glibc distribution, but it is in `/sbin` on Debian, which is not on a user's `PATH`.
  `ldd` on the binary reports linked libraries `not found` but knows nothing of
  `dlopen`ed ones.
- **Package names** for the five libraries, checked by installing them in fresh images:
  apt `libxcb1 libxkbcommon0 libxkbcommon-x11-0 libvulkan1 libwayland-client0`; dnf
  `libxcb libxkbcommon libxkbcommon-x11 vulkan-loader libwayland-client`; pacman `libxcb
  libxkbcommon libxkbcommon-x11 vulkan-icd-loader wayland` (from Arch's file lists, and
  the optional `--distros arch` run); zypper `libxcb1 libxkbcommon0 libxkbcommon-x11-0
  libvulkan1 libwayland-client0` (openSUSE's names; not run here).
- **Vulkan driver.** The loader alone draws nothing. Drivers register a JSON file in
  `/usr/share/vulkan/icd.d` or `/etc/vulkan/icd.d`. Without one, wgpu falls back to GL,
  a path that is untested here. In the Fedora test, installing the five packages also
  brought a Vulkan driver; on Debian and Ubuntu (`--no-install-recommends`) it didn't.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Per-user `~/.local/opt/iridis/<version>` + `current` link + `~/.local/bin` link + launcher entry; checks first; a record for uninstall** | — | One command, no root, upgrades in place | App menu, dock grouping | Distribution packages must be named per family |
| B. System-wide `/opt/iridis` with sudo | — | A password prompt in an alpha; root writing files | Same | Root runs an unsigned script |
| C. Run from the extracted folder only | — | No menu entry, no `iridis` on `PATH` | None | Testers lose track of the folder |
| D. Sample project installed beside the binary | — | Session never restored from the menu | — | User edits lost on upgrade |

## Decision
Option A. `install.sh` (POSIX sh, `set -eu`, shellcheck-clean):
1. **Checks, before writing anything:** `HOME` is an absolute folder without a line
   break; the package is complete; `VERSION` holds only `[A-Za-z0-9._+-]`; the machine
   is x86-64; `getconf GNU_LIBC_VERSION` says glibc ≥ 2.35 (otherwise it names the
   supported releases). It then checks the libraries in its `LIBS` table (each one the
   binary links, ADR 1211, plus the `dlopen`ed `libvulkan.so.1` and
   `libwayland-client.so.0`) with `ldconfig -p` (also `/sbin/ldconfig` and
   `/usr/sbin/ldconfig`), keeping only `x86-64` entries. Without a cache it uses `ldd`,
   then the standard library folders. If any is missing, it prints the libraries and one
   command for the distribution, found from `/etc/os-release` `ID` then `ID_LIKE`: `sudo
   apt install …` (Debian, Ubuntu, Mint, Pop!_OS, elementary, Zorin, …), `sudo dnf
   install …` (Fedora, RHEL, CentOS, Rocky, Alma, …), `sudo pacman -S --needed …` (Arch,
   Manjaro, EndeavourOS, …) or `sudo zypper install …` (openSUSE, SLE). It then exits 1
   with "Nothing was installed." Unknown distributions get the library names.
2. **Warns** when no Vulkan driver is registered (`icd.d` in `/usr/share`, `/etc`,
   `/usr/local/share` and the data home; `VK_ICD_FILENAMES`/`VK_DRIVER_FILES` count),
   naming Mesa's package (`mesa-vulkan-drivers`; per-GPU packages on Arch and openSUSE).
   It installs anyway.
3. **Refuses** to overwrite a `~/.local/bin/iridis` that is not its own link, a launcher
   entry it didn't write (no `X-Iridis-Installed-By=install.sh` line), or a non-folder at
   `~/.local/opt/iridis`.
4. **Installs** into `~/.local/opt/iridis/.staging-<pid>` (`bin/iridis`, `uninstall.sh`,
   `README.md`, notices, `VERSION`, a `.iridis-install` marker), renames it to
   `<version>` (replacing an existing copy of the same version), points `current` at it
   (a relative link), links `~/.local/bin/iridis` to `~/.local/opt/iridis/current/bin/iridis`,
   and writes `$XDG_DATA_HOME/applications/dev.iridis.Iridis.desktop` (atomically, from
   the template). The binary is in `bin/`, away from any `sample_project`, so the session
   is restored. The sample project stays in the extracted folder, and the script prints
   the command to open it.
5. **The launcher entry:** `Type=Application`, `Version=1.4` (Ubuntu 22.04's
   `desktop-file-validate` knows no later version), `Name=Iridis`, `GenericName=Elixir
   IDE`, `Exec="<absolute path>" %F` quoted by the Desktop Entry rules (`\ " $` and
   backtick escaped, `%` doubled, then backslashes doubled), `TryExec`,
   `Categories=Development;IDE;`, `Keywords`, `StartupNotify=true`,
   `StartupWMClass=dev.iridis.Iridis`, `X-Iridis-Version`,
   `X-Iridis-Installed-By=install.sh`. No `Icon` (none exists) and no `MimeType`.
   `update-desktop-database` runs if present, ignoring failures. `gtk-update-icon-cache`
   is not run because no icon is installed.
6. **Records** what lies outside `~/.local/opt/iridis` in `.install-record`: the link,
   the entry, a `mimeinfo.cache` it caused to be created, and each folder it made.
   Earlier lines are kept, so a changed `XDG_DATA_HOME` is still undone.
7. **Removes older versions** after the switch: only real folders with the marker, plus
   leftover `.staging-*` and `.old-*`. A running older Iridis keeps working (Linux keeps
   the deleted file open; ide-proc's reaper already falls back to `/proc/self/exe`).
8. **Says** "installed", "installed, replacing <old>" or "was already installed;
   reinstalled it", how to start it, how to open the sample, how to uninstall, and, if
   `~/.local/bin` is not on `PATH`, the `export PATH=…` line (and fish's
   `fish_add_path`).

`uninstall.sh` (installed as `~/.local/opt/iridis/current/uninstall.sh`; its body is a
function called on the last line, so deleting its own folder is safe) reads the record,
removes the link only if it still points at Iridis and the entry only if it carries the
marker, removes `~/.local/opt/iridis`, removes the `mimeinfo.cache` it created if no other
entry is beside it (otherwise refreshes it), and `rmdir`s the folders install made, deepest
first, if they are empty. It keeps `~/.local/state/iridis`, `~/.cache/iridis` and
`~/.elixir-install`, and prints where they are.

Neither script uses sudo, and neither writes outside `$HOME` (or the user's own
`XDG_DATA_HOME`).

## Reasoning
1. **Performance.** Nothing at run time. The install is two copies and a few links.
2. **Developer experience.** Every failure says what to do. A missing library costs one
   pasted line. Upgrades are the same command, and uninstall is exact.
3. **UI polish.** A proper menu entry that groups with the window. The icon waits for
   artwork.

## Tests
Unit: `linux::tests::desktop_entry_has_the_keys_and_placeholders_install_fills`,
`package_layout_modes_and_archive`, `scripts_parse_and_pass_shellcheck_where_installed`,
`printed_command_is_read_back`, `leftovers_ignore_data_folders_and_caches_only`. The
scripts are shellcheck 0.8.0 clean (run in an `ubuntu:22.04` container). End to end in
fresh containers: ADR 1213.
