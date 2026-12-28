# Iridis for macOS

Iridis is a desktop IDE for Elixir. This is an early alpha: it works on real projects, and
it still has bugs. If something goes wrong, please tell us (see the end of this file).

This package was built on your own Mac (see `docs/demo/build-macos-locally.md` in the
repository). The macOS build is newer than the Linux and Windows ones and has had the least
testing, so reports from a Mac are especially useful.

## Start it

Double-click `Iridis.app`. The first time, Iridis opens `sample_project`, the small OTP app
with tests next to it, so you can try things before you use your own code. To open your own
project, press **⌘O** and choose its folder. From then on Iridis opens the folder you used
last. You can move the whole folder anywhere, or put `Iridis.app` in `/Applications`.

From a terminal:

```sh
open -a Iridis.app --args ~/code/my_app
```

The `--args` matters. Dropping a folder on the app's icon doesn't work yet.

The app is signed ad hoc, without an Apple developer certificate. That's fine on the Mac
that built it. If you copy the zip to another Mac through a browser or AirDrop, macOS blocks
the first launch: open **System Settings → Privacy & Security** and click **Open Anyway**.

## The first few minutes

- **Trust.** Opening a folder never runs anything in it. The first time you open a project,
  Iridis asks **Trust this folder?** **Trust Folder** lets it run Mix, compile and start
  the language server. **Open in Restricted Mode** lets you read, edit and search, and runs
  nothing. You can change your mind later from the status bar.
- **Elixir.** Iridis uses the Elixir and Erlang/OTP your project asks for (`.tool-versions`,
  `mise.toml`), the ones from Homebrew, or the ones on your `PATH`. If it finds none, a
  banner offers **Set Up Elixir…**. It shows what it would download (official builds,
  checked by SHA-256) and installs them only after you agree.
- **Language server.** In a trusted project, Iridis offers to download Expert, the Elixir
  language server, for diagnostics, hover, completion and go to definition. It asks first.
- **Shortcuts.** A welcome sheet lists the keys worth knowing. Open it again from
  **Help → What's New and Shortcuts**. ⇧⌘P opens the command palette, which has every
  command.

The user guide covers every feature:
<https://github.com/jwsinner/iridis/blob/main/docs/user-guide.md>

## Where things are

| What | Where |
|---|---|
| The app | `Iridis.app`, wherever you put it |
| Settings, trusted folders, sessions, unsaved-text recovery | `~/Library/Application Support/Iridis/` |
| Logs | `~/Library/Application Support/Iridis/logs/iridis.log` |
| Caches, the downloaded Expert | `~/Library/Caches/Iridis/` |
| An Elixir that Iridis installed | `~/.elixir-install/` |

**Help → Open Log Folder** opens the logs.

## Reporting a problem

Open an issue at <https://github.com/jwsinner/iridis/issues/new/choose>. The most useful
thing to attach is a diagnostics file: **Help → Export Diagnostics…**. It collects the
version, macOS version, graphics, the logs and your settings into one zip. Your user name,
paths and anything that looks like a secret are replaced first, and you see every file in
it before you save it. Iridis never uploads anything itself.

## Removing it

Move `Iridis.app` and this folder to the Trash. To remove your settings and logs too, delete
`~/Library/Application Support/Iridis` and `~/Library/Caches/Iridis`.

## Licences

Iridis is licensed under the Apache License 2.0: see `LICENSE` and `NOTICE` in this folder
(also inside `Iridis.app/Contents/Resources/`). It is built on open-source components,
whose licences and notices are in `THIRD-PARTY-NOTICES.txt`.
