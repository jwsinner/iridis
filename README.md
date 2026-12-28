# Iridis

A native desktop IDE for Elixir, with a debugger that understands the BEAM.

[![Latest release](https://img.shields.io/github/v/release/jwsinner/iridis?include_prereleases&label=release)](https://github.com/jwsinner/iridis/releases/latest)
[![Licence: Apache-2.0](https://img.shields.io/badge/licence-Apache--2.0-blue)](LICENSE)

![Iridis tracing calls to a Phoenix controller action in the running app: each call's arguments, result and duration, with the editor above](docs/demo/img/c20-trace-dark.png)

Iridis is written in Rust and drawn on the GPU. It isn't Electron or a web view. Its
features are built on what the BEAM gives you: processes, supervision trees, hot code
loading and macros. It works with the Elixir and Erlang/OTP you already have, and it
opens a project's file tree and your last file in about a tenth of a second.

**Status: early alpha.** It works on real projects every day, and it still has bugs.
A bug report is the most useful thing you can send.

## Install

### Linux

x86-64 with glibc 2.35 or newer: Ubuntu 22.04 or later, Debian 12, Fedora 36 or later,
Linux Mint 21, Pop!_OS 22.04, Arch, openSUSE Tumbleweed. Paste this into a terminal:

```sh
curl -fLO https://github.com/jwsinner/iridis/releases/latest/download/Iridis-linux-x86_64.tar.gz
tar xzf Iridis-linux-x86_64.tar.gz
./Iridis-linux-x86_64/install.sh
```

The script installs into your home folder. It doesn't ask for a password and changes nothing
outside your home folder. If a system library is missing, it prints the one command that
installs it and stops without changing anything. When it finishes, Iridis is in your app
menu and the script prints the command that opens the sample project. To remove it, run
`~/.local/opt/iridis/current/uninstall.sh`.

### Windows

Windows 10 or 11, x86-64.

1. Download [Iridis-windows-x86_64.zip](https://github.com/jwsinner/iridis/releases/latest/download/Iridis-windows-x86_64.zip).
2. Right-click the zip and choose **Extract All…**. Iridis won't run from inside the zip.
3. In the extracted folder, double-click `iridis.exe`.

The build isn't signed yet, so the first time Windows SmartScreen says it "protected your
PC". Click **More info**, then **Run anyway**. Nothing is installed; to remove Iridis,
delete the folder.

### macOS

There's no macOS download yet. The code builds for macOS, but it hasn't been tested on a
Mac, so it isn't offered until it has been. If you want to try anyway, you can
[build it on your Mac](docs/demo/build-macos-locally.md).

## First run

Each download comes with a small sample project (an OTP app with tests) to try things on
before you point Iridis at your own code. On Windows it opens by itself the first time. On
Linux, the install script prints the command that opens it. To open your own project,
press **Ctrl+O** and choose its folder.

- **Trust.** Opening a folder never runs anything in it. The first time you open a project,
  Iridis asks whether you trust it. **Trust Folder** lets it run Mix, compile and start the
  language server. **Open in Restricted Mode** lets you read, edit and search, and runs
  nothing.
- **Elixir.** Iridis uses the Elixir and OTP your project asks for (`.tool-versions`,
  `mise.toml`, asdf, mise) or the ones on your `PATH`. If it finds none, it offers to
  install official builds into your home folder, and shows you what it will download
  first.
- **Language server.** Iridis uses [Expert](https://github.com/expert-lsp/expert). It asks
  before downloading it.

The [user guide](docs/user-guide.md) covers each feature, and the keyboard shortcuts.
Using Neovim? Start with [Neovim user? Start here](docs/alpha/neovim.md).

## What's in it

- **A debugger built for the BEAM.** Breakpoints, stepping and variables, all in Elixir
  terms. Only the paused process stops, and the rest of the system keeps running. You can
  see a process's mailbox and which callers are about to time out, break when an exception
  is raised, debug a single test, and attach to the app you already started without
  restarting it. Every pipeline stage and every `case` and `with` clause is a place to
  stop. Needs OTP 29.
- **Errors you can act on.** Compile errors, crash reports and logs are grouped and
  shortened. **Go to Suspect** jumps to the most likely line and offers a fix, which you
  preview before anything changes.
- **Your running app.** Browse its processes and supervision tree, evaluate code in it,
  and trace calls.
- **Tests.** Run, filter and rerun ExUnit tests from the gutter or the test panel, with
  failures you can read.
- **Refactoring with a preview.** Rename modules, functions and variables, extract a
  function, and convert between pipes and nested calls. Every change is shown as a diff
  first, and one Undo reverts all of it. Iridis doesn't edit anything it can't show is
  affected. It lists those places for you to check.
- **Macro viewer.** See what the macro under the cursor expands to, as you type.
- **Phoenix, HEEx and Ecto.** Jump between routes, controllers, templates, schemas and
  migrations. Credo and Dialyzer results show up in Problems.
- **Git.** Stage, commit, blame and switch branches.
- **Vim mode**, with an import of your Neovim mappings, leader key and options.
- **Safe with code you didn't write.** A folder you haven't trusted runs nothing: no Mix,
  no compile-time macros, no language server.

<table>
  <tr>
    <td width="50%"><img src="docs/demo/img/dbg07-mailbox-light.png" alt="The debugger paused in a GenServer, with an argument's value shown inline and the process's waiting message in the Mailbox tab"><br><sub>Paused in a GenServer: the value inline, its mailbox below.</sub></td>
    <td width="50%"><img src="docs/demo/img/o01-compile-cascade-dark.png" alt="Three compile errors shown as short entries, each with the source line, a link to the file and a plain-words explanation"><br><sub>Compile errors, one entry each, with the likely cause marked.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/demo/img/c19-pipe-preview.png" alt="A refactoring preview converting a pipeline into nested calls, shown as a diff"><br><sub>Every refactoring is previewed as a diff.</sub></td>
    <td width="50%"><img src="docs/demo/img/c18-call-site.png" alt="The macro viewer beside a Phoenix controller, showing what use ShopWeb, :controller expands to"><br><sub>The macro viewer: what <code>use ShopWeb, :controller</code> expands to.</sub></td>
  </tr>
</table>

Supported: Elixir 1.19 and 1.20 on OTP 27, 28 and 29. The debugger needs OTP 29;
everything else works on all three.

## Privacy

There's no account and no telemetry. Iridis goes online only to download what you agree
to (the language server, or an Elixir toolchain) and to search Hex when you ask it to.
Bug reports are files you attach yourself. Nothing is uploaded.

## Known issues

This is an alpha. The main gaps:

- **Linux gets the most testing.** Features are developed and tested on Linux first. The
  Windows build is made from the same code, but it has had far fewer hours of real use.
- **No macOS download yet** (see [Install](#macos)).
- **The builds aren't signed yet**, so Windows asks once before it runs Iridis.
- **The debugger can't attach to remote or distributed nodes yet**, and it needs OTP 29.
- **Rename uses Iridis's own engine**, because Expert has no rename yet. Anything it can't
  prove is affected is listed for you to check, not edited.

The [release notes](docs/alpha/release-notes.md) describe what works in detail, and the
[full list of open items](docs/alpha/known-limitations.md) is generated from the project's
tickets.

## Reporting a problem

[Open an issue](https://github.com/jwsinner/iridis/issues/new/choose). The most useful
thing to attach is a diagnostics file: in Iridis, click the **?** button at the right of
the toolbar and choose **Export Diagnostics…**. It collects the version, your OS and GPU, the
logs and your settings into one zip. Your user name, paths and anything that looks like a
secret are replaced first, and you see every file in it before you save it.

## Building from source

You need [Rust](https://rustup.rs) (the exact toolchain is pinned in
`rust-toolchain.toml`, and rustup installs it for you) and
[`just`](https://github.com/casey/just).

```sh
git clone https://github.com/jwsinner/iridis.git
cd iridis
just run      # build and start the app
just check    # format, lints, tests, guardrails and licence checks
```

To build the same packages as the release, see the guides for
[Linux](docs/demo/build-linux-locally.md), [Windows](docs/demo/build-windows-locally.md)
and [macOS](docs/demo/build-macos-locally.md).

## Contributing

Bug reports and ideas are welcome in [issues](https://github.com/jwsinner/iridis/issues).
Before you open a pull request, read [CONTRIBUTING.md](CONTRIBUTING.md). Each commit needs
a `Signed-off-by` line (`git commit -s`).

Design and planning documents: the [specification](spec.md), the
[decision records](docs/adr/), the [tickets](docs/spec/tickets.md) and the
[progress log](docs/progress.md).

## Licence

Iridis is licensed under the [Apache License 2.0](LICENSE). The third-party software in its
builds is listed, with its licences, in `THIRD-PARTY-NOTICES.txt` inside each download.
"Iridis" is a working name, and the licence doesn't grant use of it as a trademark.
