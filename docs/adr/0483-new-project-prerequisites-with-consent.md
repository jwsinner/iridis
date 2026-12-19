# 0483 — New Project: prerequisites (Elixir, Hex, Rebar3, generator archives) installed only on an explicit click, with the command shown

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
A fresh machine has Elixir (or not), maybe Hex, rarely Rebar3, and usually neither
`phx_new` nor `igniter_new`. Installing them changes the user's Mix home and downloads
code, so it needs consent (G9's spirit: nothing runs that the user did not ask for).

## Research
- Mix's paths: `MIX_HOME`, else `MIX_XDG` → `$XDG_DATA_HOME/mix` (or
  `~/.local/share/mix`), else `~/.mix`; archives in `MIX_ARCHIVES` or `<mix home>/archives`
  (a `name-version/` directory or a `.ez`); Rebar3 at
  `<mix home>/elixir/<major>-<minor>-otp-<otp>/rebar3` or `MIX_REBAR3`.
- `mix archive.install hex phx_new 1.8.19 --force` installs without a prompt; `mix
  local.hex --force`, `mix local.rebar --force` likewise.
- Run inside a folder with a `mix.exs`, Mix evaluates it; these commands must not.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Install what is missing on Create | — | Surprise downloads | One click |
| **B. A row per missing prerequisite with the exact command and an Install button; Create says "Install X first"** | Reading the archives is a directory listing on a worker | The user sees and approves each command | Clear |
| C. Tell the user to run the commands in a terminal | — | Copy and paste | Poor |

## Decision
- The toolchain is resolved with no project (`Request::no_project()`) on a worker when the
  wizard opens and cached for the session; the archives and Rebar3 are read from disk.
- Missing Elixir → **Set Up Elixir…** opens the C-14 toolchain doctor and returns to the
  wizard after it closes or installs.
- Missing Hex (when a generator or a package needs it), Rebar3 (Phoenix and most deps
  need it), or the generator archive → a **Required** row with the exact command
  (`mix archive.install hex phx_new <latest on hex.pm> --force`) and **Install …**. A newer
  generator on hex.pm → an **Optional** "Update to …" row.
- Installs run in a private empty directory (0700, created fresh) so no `mix.exs` is
  evaluated, through ide-proc's supervisor, with output streamed to Output and Cancel.

## Consequences
Installing an archive is per user, not per project; the row says what it installs and
where it comes from (hex.pm), and nothing installs without the click.
