# Iridis for Linux (alpha test build)

Iridis is an IDE for Elixir. This is a test build: please break it and tell us how.

It runs on 64-bit x86 Linux with glibc 2.35 or newer: Ubuntu 22.04 and later, Debian 12,
Fedora 36 and later, Linux Mint 21, Pop!_OS 22.04, Arch, openSUSE Tumbleweed. It does not
run on Alpine (musl) or NixOS, or on ARM.

## Install

In the folder where you downloaded the package:

```sh
tar xzf Iridis-demo-linux-x86_64.tar.gz && ./Iridis-demo-linux-x86_64/install.sh
```

No password is asked and nothing outside your home folder changes. The script:

- checks the few system libraries Iridis needs. If one is missing, it prints the exact
  command to install it (for example `sudo apt install libxkbcommon-x11-0`) and stops
  without installing anything. Run that command, then run `install.sh` again;
- copies Iridis to `~/.local/opt/iridis/`, puts an `iridis` command in `~/.local/bin`
  and adds Iridis to your app menu;
- tells you if `~/.local/bin` is not on your `PATH`, with the line to add.

To update, download the new package and run its `install.sh` the same way. Your settings,
open tabs and recovery data stay.

Just looking? Run `./Iridis-demo-linux-x86_64/iridis` without installing. It opens the
sample project next to it.

## First run

Start **Iridis** from your app menu, or from a terminal:

```sh
iridis                     # the folder you used last
iridis ~/code/my_app       # a project folder
iridis lib/my_app.ex:12    # a file, at line 12
```

To try the sample project (a small OTP app):
`iridis ~/Downloads/Iridis-demo-linux-x86_64/sample_project` (wherever you extracted it).

- **Trust.** Opening a folder never runs anything in it. A folder you haven't trusted opens
  behind a **Trust this folder?** dialog. **Trust Folder** lets Iridis start Elixir, Mix
  and the language server for it. **Open in Restricted Mode** opens it for reading and
  editing only.
- **Elixir.** Iridis uses the Elixir and Erlang/OTP your project asks for through asdf or
  mise (`.tool-versions`, `mise.toml`), or the ones on your `PATH`. If it finds none, a
  banner offers **Set Up Elixir…**, which shows what it would download (official builds,
  checked by SHA-256) and installs them into `~/.elixir-install` after you agree. Your
  shell files change only if you click **Add to my shell profile…**.
- **Language server.** In a trusted project, Iridis offers to download Expert, the Elixir
  language server, and asks first. It gives diagnostics, hover, completion and
  go-to-definition.
- A **Welcome** sheet lists the keys worth knowing. Help → **What's New and Shortcuts**
  opens it again. The full feature tour is in `docs/demo/README-windows.md` in the
  repository; everything there applies on Linux, with Ctrl where it says Ctrl.

Iridis draws with Vulkan. If the window stays black or Iridis does not start, check that
your GPU's Vulkan driver is installed (`install.sh` warns when it finds none): Mesa's
`mesa-vulkan-drivers` on Ubuntu, Debian and Fedora, or NVIDIA's own driver. In a virtual
machine without 3D acceleration Iridis draws with Mesa's software Vulkan. On Ubuntu 22.04
and Debian 12 its window may then stay black (we saw this in our tests; Ubuntu 24.04 and
Fedora draw it). Please tell us if it happens to you.

## Where things are

| What | Where |
|---|---|
| The app | `~/.local/opt/iridis/current/` |
| Settings, logs, sessions, unsaved-text recovery | `~/.local/state/iridis/` |
| Logs | `~/.local/state/iridis/logs/iridis.log` (the previous run: `iridis.previous.log`) |
| Caches, the downloaded Expert | `~/.cache/iridis/` |
| An Elixir that Iridis installed | `~/.elixir-install/` |

The command palette's **Open Log Folder** opens the logs. If Iridis closes unexpectedly,
start it from a terminal with `iridis`: the error is printed there.

## Reporting a problem

Open an issue at <https://github.com/jwsinner/iridis/issues> with the bug template (its
fields are in `docs/alpha/issue-template.md`). Help → **Export Diagnostics…** collects the version,
system, GPU, toolchain report, logs and settings into one zip you can read before you
send it; your user name and paths are replaced. Please say which distribution and desktop
you use (for example "Ubuntu 24.04, GNOME on Wayland"), and attach the `.build.txt` that
came with the package if you have it.

## Uninstall

```sh
~/.local/opt/iridis/current/uninstall.sh
```

It removes the app, the `iridis` command and the app menu entry, and keeps your settings,
logs and recovery data. It prints where they are; delete `~/.local/state/iridis` and
`~/.cache/iridis` too to remove everything.

## Third-party software

Iridis is built on open-source components. Their licences and notices are in
`THIRD-PARTY-NOTICES.txt`, next to this file and in `~/.local/opt/iridis/current/`.

Iridis itself is licensed under the Apache License 2.0: see `LICENSE` and `NOTICE`, next
to the third-party notices.
