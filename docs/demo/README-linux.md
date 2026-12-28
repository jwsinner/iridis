# Iridis for Linux

Iridis is a desktop IDE for Elixir. This is an early alpha: it works on real projects, and
it still has bugs. If something goes wrong, please tell us (see the end of this file).

It runs on 64-bit x86 Linux with glibc 2.35 or newer: Ubuntu 22.04 and later, Debian 12,
Fedora 36 and later, Linux Mint 21, Pop!_OS 22.04, Arch and openSUSE Tumbleweed. It doesn't
run on Alpine (musl), on NixOS, or on ARM.

## Install

In the folder where you extracted the package:

```sh
./Iridis-linux-x86_64/install.sh
```

It doesn't ask for a password and changes nothing outside your home folder. The script:

1. checks the few system libraries Iridis needs. If one is missing, it prints the command
   that installs it (for example `sudo apt install libxkbcommon-x11-0`) and stops without
   installing anything. Run that command, then run `install.sh` again;
2. copies Iridis to `~/.local/opt/iridis/`, puts an `iridis` command in `~/.local/bin` and
   adds Iridis to your app menu;
3. prints the command that opens the sample project, and tells you if `~/.local/bin` isn't
   on your `PATH` yet, with the line to add.

To update, download the new package and run its `install.sh` the same way. Your settings,
open tabs and recovery data stay.

Just looking? Run `./Iridis-linux-x86_64/iridis` without installing. It opens the sample
project next to it.

## Start it

Start **Iridis** from your app menu, or from a terminal:

```sh
iridis                     # the folder you used last
iridis ~/code/my_app       # a project folder
iridis lib/my_app.ex:12    # a file, at line 12
```

The package comes with `sample_project`, a small OTP app with tests, so you can try things
before you use your own code. `install.sh` prints the command that opens it. To open your
own project from inside Iridis, press **Ctrl+O** and choose its folder.

## The first few minutes

- **Trust.** Opening a folder never runs anything in it. The first time you open a project,
  Iridis asks **Trust this folder?** **Trust Folder** lets it run Mix, compile and start
  the language server. **Open in Restricted Mode** lets you read, edit and search, and runs
  nothing. You can change your mind later from the status bar.
- **Elixir.** Iridis uses the Elixir and Erlang/OTP your project asks for through asdf or
  mise (`.tool-versions`, `mise.toml`), or the ones on your `PATH`. If it finds none, a
  banner offers **Set Up Elixir…**. It shows what it would download (official builds,
  checked by SHA-256) and installs them into `~/.elixir-install` only after you agree. Your
  shell files change only if you click **Add to my shell profile…**.
- **Language server.** In a trusted project, Iridis offers to download Expert, the Elixir
  language server, for diagnostics, hover, completion and go to definition. It asks first.
- **Shortcuts.** A welcome sheet lists the keys worth knowing. Open it again from the **?**
  button at the right of the toolbar → **What's New and Shortcuts**. Ctrl+Shift+P opens the
  command palette, which has every command.

The user guide covers every feature:
<https://github.com/jwsinner/iridis/blob/main/docs/user-guide.md>

## Where things are

| What | Where |
|---|---|
| The app | `~/.local/opt/iridis/current/` |
| Settings, trusted folders, sessions, unsaved-text recovery | `~/.local/state/iridis/` |
| Logs | `~/.local/state/iridis/logs/iridis.log` (the run before: `iridis.previous.log`) |
| Caches, the downloaded Expert | `~/.cache/iridis/` |
| An Elixir that Iridis installed | `~/.elixir-install/` |

The command palette's **Open Log Folder** opens the logs.

## If something goes wrong

- **`iridis: command not found`.** `~/.local/bin` isn't on your `PATH` yet. Use
  `~/.local/bin/iridis` for now, or add `export PATH="$HOME/.local/bin:$PATH"` to
  `~/.profile` and open a new terminal (on some systems, log out and back in).
- **The window stays black, or Iridis doesn't start.** Iridis draws with Vulkan, so your
  graphics card needs a Vulkan driver. `install.sh` warns when it finds none. On Ubuntu,
  Debian and Fedora, install `mesa-vulkan-drivers` (Intel and AMD); NVIDIA's own driver
  includes one. In a virtual machine without 3D acceleration, Iridis falls back to Mesa's
  software Vulkan, and on Ubuntu 22.04 and Debian 12 the window may then stay black.
- **Iridis closes unexpectedly.** Start it from a terminal with `iridis`: the error is
  printed there, and the log (above) has the details.

## Reporting a problem

Open an issue at <https://github.com/jwsinner/iridis/issues/new/choose>. The most useful
thing to attach is a diagnostics file: click the **?** button at the right of the toolbar
and choose **Export Diagnostics…**. It collects the version, your distribution, graphics
card, the logs and your settings into one zip. Your user name, paths and anything that
looks like a secret are replaced first, and you see every file in it before you save it.
Iridis never uploads anything itself. Please also say which desktop you use (for example
"Ubuntu 24.04, GNOME on Wayland").

## Uninstall

```sh
~/.local/opt/iridis/current/uninstall.sh
```

It removes the app, the `iridis` command and the app menu entry, and keeps your settings,
logs and recovery data. It prints where they are: delete `~/.local/state/iridis` and
`~/.cache/iridis` too to remove everything.

## Licences

Iridis is licensed under the Apache License 2.0: see `LICENSE` and `NOTICE`, next to this
file and in `~/.local/opt/iridis/current/`. It is built on open-source components, whose
licences and notices are in `THIRD-PARTY-NOTICES.txt` in the same places.
