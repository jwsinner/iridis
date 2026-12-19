# 0481 — New Project: validate the app name, module and location before running anything

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
A bad name fails inside the generator after it has started (and `mix phx.new` then
leaves a half-written folder), or worse, succeeds with a name that shadows a standard module.

## Research
- `mix new` requires `^[a-z][a-z0-9_]*$` and refuses names of Mix's reserved apps
  (`elixir`, `mix`, `ex_unit`, `iex`, `logger`, `eex`, the Erlang/OTP apps such as
  `kernel`, `stdlib`, `crypto`, `ssl` …) and module names that already exist.
- `mix phx.new` also refuses `server` and `table`, checks every prefix of the module
  (`Foo.Bar` checks `Foo`), and needs `<Module>Web` free as well.
- The location must exist and be a directory; the project folder (`<app>`, or
  `<app>_umbrella` for a Phoenix umbrella) must not exist.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Let the generator report errors | A process per try | Errors after the click; partial folders | Late |
| **B. The same rules in Rust, checked on every keystroke; the location checked on a worker** | Microseconds; one `stat` off-thread | The message appears under the field | Immediate |

## Decision
`names::validate_app` and `validate_module(name, every_prefix)` with the reserved lists
above plus `hex`, `phx_new` and `igniter_new` (the archives' own apps), and a list of
Elixir's top-level modules and the tools' namespaces (`Enum`, `String`, `Mix`, `Logger`,
`ExUnit`, `Igniter`, `Phx` …). `stage::check_target` runs on a background thread after each location or name
change (debounced) and reports NoLocation / LocationMissing / LocationNotDir / Exists.
Create stays disabled and the footer says why until both pass.

## Consequences
The generator can still refuse something new; its error is shown in Output and nothing is
left behind (ADR 0486).
