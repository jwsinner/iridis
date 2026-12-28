# Iridis for Windows

Iridis is a desktop IDE for Elixir. This is an early alpha: it works on real projects, and
it still has bugs. If something goes wrong, please tell us (see the end of this file).

It runs on Windows 10 and 11 (x86-64) with any graphics card from the last decade
(Direct3D 11). Nothing is installed: Iridis runs from this folder.

## Start it

1. If you haven't yet, right-click the zip and choose **Extract All…**. Iridis won't run
   from inside the zip.
2. In the extracted folder, double-click `iridis.exe`.
3. The first time, Windows SmartScreen says it "protected your PC", because the build isn't
   signed yet. Click **More info**, then **Run anyway**. It asks only once.

Iridis opens `sample_project`, a small OTP app with tests, so you can try things before you
use your own code. To open your own project, press **Ctrl+O** and choose its folder. From
then on Iridis opens the folder you used last. You can also start it from a terminal:

```bat
iridis.exe C:\code\my_app
iridis.exe C:\code\my_app\lib\my_app.ex:12
```

## The first few minutes

- **Trust.** Opening a folder never runs anything in it. The first time you open a project,
  Iridis asks **Trust this folder?** **Trust Folder** lets it run Mix, compile and start
  the language server. **Open in Restricted Mode** lets you read, edit and search, and runs
  nothing. You can change your mind later from the status bar.
- **Elixir.** Iridis uses the Elixir and Erlang/OTP your project asks for (`.tool-versions`,
  `mise.toml`) or the ones on your `PATH`. If it finds none, a banner offers
  **Set Up Elixir…**. It shows what it would download (official builds, checked by SHA-256)
  and installs them only after you agree.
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
| The app | this folder |
| Settings, trusted folders, sessions, unsaved-text recovery | `%LOCALAPPDATA%\Iridis\` |
| Logs | `%LOCALAPPDATA%\Iridis\logs\iridis.log` (the run before: `iridis.previous.log`) |
| An Elixir that Iridis installed | `%USERPROFILE%\.elixir-install\` |

The command palette's **Open Log Folder** opens the logs.

## If something goes wrong

- **SmartScreen shows no "Run anyway" button.** The PC's policy blocks unsigned apps, so
  Iridis can't run on it until the builds are signed.
- **You'd rather not see the SmartScreen prompt.** Before extracting, right-click the zip →
  **Properties**, tick **Unblock** and click **OK**. Then extract it.
- **The window stays blank or Iridis closes at once.** Update your graphics driver and try
  again. The log (above) usually says why it stopped.
- **The language server shows an error in the status bar.** Click it to restart. If it keeps
  failing, Export Diagnostics (below) includes its log.

## Reporting a problem

Open an issue at <https://github.com/jwsinner/iridis/issues/new/choose>. The most useful
thing to attach is a diagnostics file: click the **?** button at the right of the toolbar
and choose **Export Diagnostics…**. It collects the version, Windows version, graphics
card, the logs and your settings into one zip. Your user name, paths and anything that
looks like a secret are replaced first, and you see every file in it before you save it.
Iridis never uploads anything itself.

## Removing it

Delete this folder. To remove your settings and logs too, delete `%LOCALAPPDATA%\Iridis`.

## Licences

Iridis is licensed under the Apache License 2.0: see `LICENSE` and `NOTICE` in this folder.
It is built on open-source components, whose licences and notices are in
`THIRD-PARTY-NOTICES.txt`.
