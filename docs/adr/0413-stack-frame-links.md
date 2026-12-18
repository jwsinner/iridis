# 0413 — Stack-frame links in run, test, IEx and terminal output

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-06, under spec §13.0 · **Tickets:** C-06 (applies ADR 0345's read-only rule)

## Context
Elixir prints frames as `(app 0.1.0) lib/x.ex:3: Mod.fun/2`, compile errors as
`lib/foo.ex:12:5:`, Erlang as `(stdlib 8.1.3) erl_eval.erl:1048: …`, and paths may point
into `deps/`, an umbrella app, or the Elixir/OTP installation. Output arrives in the RUN
dock (Mix jobs, tests), the CONSOLE (pipe log or IEx terminal) and terminal tabs. Links
must open the right file and line; workspace files editable, dependency and toolchain
sources read-only (ADR 0345).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A hand scanner (`ide_term::links::find`) that triggers on `:` followed by digits, walks back over path characters, accepts Elixir/Erlang extensions (.ex .exs .erl .hrl .eex .heex .leex .sface .yrl .xrl), takes `:col` and the `(app vsn)` prefix; resolution (`resolve`) off the UI thread against `Roots` (project, cwd, umbrella apps, `deps/` or `MIX_DEPS_PATH`, Elixir's `lib/<app>`, OTP's `lib/<app>-<vsn>/src`)** | A byte scan per visible line; nothing for lines without `:digit` | One module, unit-tested on every form | Pipe output: links underlined, plain click; terminals: Ctrl+click (Cmd on macOS) with hover underline, as in VS Code and iTerm | Paths without an extension (`nofile:1`, `iex:1`) are not links, on purpose |
| B. A regex per line | Slower, `regex` in a hot path | Simple | Same | — |
| C. OSC 8 hyperlinks only | Free | Elixir does not emit them | — | — |

## Decision
Option A. Classification: `Origin::Workspace` (editable), `Dependency(name)`,
`Toolchain(app)`, `Other` (`_build`, outside the project): read-only, with a status-bar
note ("Dependency source `plug` (read-only)"). In an untrusted folder the toolchain roots
come from the static (files-only) resolution: only paths are read.

## Consequences
- Verified in the GUI: a workspace frame opens `lib/sample_bank/money.ex` at line 23; the
  `stdlib` frame opens `otp-29.2/lib/stdlib-8.1.3/src/erl_eval.erl` read-only; the
  `elixir` frame opens `lib/elixir/lib/code.ex` read-only.
- Deferred: links that wrap across terminal rows, OSC 8, column placement (the editor
  opens at the line).
