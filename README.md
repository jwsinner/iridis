# Iridis

A native desktop IDE built for Elixir and the BEAM. Iridis is a working name.

**Status: early alpha.** It's usable every day on real projects, and things will still break. Bug reports are the most useful thing you can send.

Iridis isn't Electron or a web view. It's written in Rust and drawn on the GPU, and it opens a project's tree and your last file in about a tenth of a second. Its features are built on what the runtime gives you: processes, supervision trees, hot code loading and macros.

## What's in it

- **A debugger built for the BEAM.** Breakpoints, stepping and variables with Elixir names. Only the paused process stops; the rest of the system keeps running. You can see a process's mailbox and the callers about to time out, break on raise, and debug a single test. Every pipeline stage and every `case`/`with` clause is a place you can stop. Needs OTP 29.
- **Errors you can act on.** Compile errors, crash reports and logs are shown without the flood. Go to Suspect takes you to the most likely line and offers the fix.
- **Runtime view and supervision graph.** Look at your running app's processes and supervision tree, and evaluate and trace in it.
- **Test cockpit.** Run, filter and rerun ExUnit tests, with failures you can read.
- **Safe refactoring.** Rename modules, functions and variables, extract functions, and convert between pipes and calls. Every change is previewed, and one undo reverts it all. Iridis never edits a place it can't prove is affected.
- **Macro viewer.** See what the macro under your cursor expands to as you type.
- **Phoenix, HEEx and Ecto.** Navigate routes, templates, schemas and migrations. Credo and Dialyzer results appear in Problems.
- **Vim mode, and Import from Neovim.** It brings your mappings, leader key and options across.
- **Git** without leaving the editor: stage, commit, blame and branches.
- **Safe with code you didn't write.** A folder you haven't trusted runs nothing: no `mix`, no compile-time macros, no language server. You can still read, edit and search it.

It uses your own toolchain: Elixir and Erlang/OTP from `.tool-versions`, `mise.toml`, asdf, mise or `PATH`. The language server is [Expert](https://github.com/expert-lsp/expert), downloaded only when you agree. Iridis has no account and no telemetry. It goes online only to download what you've agreed to (the language server, or an Elixir toolchain) and to search Hex when you ask.

Supported: Elixir 1.19 and 1.20 on OTP 27, 28 and 29.

## Try it

Downloads are on the [demo-latest release](https://github.com/jwsinner/iridis/releases/tag/demo-latest).

**Linux** (x86-64, glibc 2.35 or newer: Ubuntu 22.04+, Debian 12, current Fedora and Arch). It installs into your home folder, with no sudo:

```sh
gh release download demo-latest -R jwsinner/iridis -p 'Iridis-demo-linux-x86_64.tar.gz'
tar xzf Iridis-demo-linux-x86_64.tar.gz && ./Iridis-demo-linux-x86_64/install.sh
```

**Windows** (10 or 11, x86-64): download `Iridis-demo-windows-x86_64.zip`, unzip it and run `iridis.exe`. The build isn't signed, so SmartScreen will ask once (**More info → Run anyway**).

**macOS:** there's no download yet. You can build one on your Mac from a clone; see [docs/demo/build-macos-locally.md](docs/demo/build-macos-locally.md).

Each download has a README that covers the first run: the trust prompt, where Elixir comes from, the language server, and where logs go. The full tour of features and keys is in [docs/demo/README-windows.md](docs/demo/README-windows.md).

**Before you start, read the gaps:** [what doesn't work yet](docs/alpha/known-limitations.md). The [release notes](docs/alpha/release-notes.md) describe everything that does.

## Reporting a problem

[Open an issue](https://github.com/jwsinner/iridis/issues/new/choose) using the bug template. The toolbar's **?** → **Export Diagnostics…** saves a zip of your logs with your user name and paths redacted, and shows you every file before you send it.

## Building from source

You need the Rust toolchain pinned in `rust-toolchain.toml` and [`just`](https://github.com/casey/just).

```sh
just check   # fmt, clippy, tests, guardrails, cargo-deny
just run     # run the desktop app
```

To build the same packages as the release, see [Linux](docs/demo/build-linux-locally.md), [Windows](docs/demo/build-windows-locally.md) and [macOS](docs/demo/build-macos-locally.md).

## Project documents

- [Specification](spec.md)
- [Tickets](docs/spec/tickets.md)
- [Decision records](docs/adr/)
- [Progress log](docs/progress.md)

## Contributing

Bug reports and ideas are welcome in [issues](https://github.com/jwsinner/iridis/issues). Before you open a pull request, read [CONTRIBUTING.md](CONTRIBUTING.md). Each commit needs a `Signed-off-by` line (`git commit -s`).

## Licence

Iridis is licensed under the [Apache License 2.0](LICENSE). The third-party software in its builds is listed, with its licences, in `THIRD-PARTY-NOTICES.txt` inside each download. "Iridis" is a working name, and the licence doesn't grant use of it as a trademark.
