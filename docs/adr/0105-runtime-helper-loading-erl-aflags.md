# 0105 — Loading the runtime helper: `ERL_AFLAGS` `-pa` + `-s`, modules preloaded at boot (spec §8.8.1 deviation)

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-12, under spec §13.0 (lead agent reviews) · **Tickets:** A-12  
**Spec deviation:** spec §8.8.1 says the helper is "loaded via `-pa` and started via `-s`
(passed through `ELIXIR_ERL_OPTIONS` or `iex --erl`)". This record keeps `-pa` and `-s` but
passes them through `ERL_AFLAGS`, the mechanism A-11 adopted for the ExUnit formatter
(ADR 0092). Proposed spec edit at the end.

## Context
The helper must load into whatever the user runs (`iex -S mix`, `mix phx.server`,
`mix run --no-halt`, `elixir`, `erl`), on Linux, macOS and Windows, without touching the
project, its dependencies, `_build` or releases (spec §8.8.1). The lead asked whether Mix's
code-path pruning, which defeats `ELIXIR_ERL_OPTIONS="-pa <dir>"` for A-11, also affects
`iex -S mix` and `mix phx.server` for the helper's `-pa` + `-s` start.

## Research
Verified on Elixir 1.20.5 / OTP 29.2 in `fixtures/otp` (no Phoenix fixture exists;
`mix phx.server` runs the same `app.start` → `compile` → `loadpaths` path as `mix run`, which
is where pruning happens, so it behaves like the `mix run` rows):

| Launch | Mechanism | `Code.ensure_loaded(:iridis_helper_term)` after Mix started |
|---|---|---|
| `mix run -e …` | `ELIXIR_ERL_OPTIONS="-pa <ebin>"` | `{:error, :nofile}` (pruned) |
| `iex -S mix` | `ELIXIR_ERL_OPTIONS="-pa <ebin>"` | `{:error, :nofile}` (pruned) |
| `elixir -e …` (no Mix) | `ELIXIR_ERL_OPTIONS="-pa <ebin>"` | `{:module, …}` |
| `iex -S mix` | `ERL_AFLAGS="-pa \"<ebin>\" -s iridis_helper start"`, channel vars set | `{:module, …}`; `ERL_AFLAGS` restored (unset), token unset |
| `mix run --no-halt` (all 13 `helper_elixir` tests, 4 cells) | same | helper serves requests for the whole run |

So yes: pruning affects `iex -S mix` (and therefore `mix phx.server`) exactly as it affects
`mix test`. It does not hurt the helper because `-s iridis_helper start` runs during boot,
before Elixir's own `-s elixir start_cli` (`ERL_AFLAGS` flags come first on the command
line), and `start/0` calls `code:ensure_loaded/1` on all three modules before spawning the
connection process: modules already loaded survive pruning (A-11's finding). The helper
never loads code lazily afterwards.

The other A-11 findings carry over unchanged: `bin/elixir` expands `$ELIXIR_ERL_OPTIONS`
unquoted (a cache path with a space breaks) and `elixir.bat` substitutes it into cmd
syntax; erlexec parses `ERL_AFLAGS` with the same double-quote rules on every OS. `iex
--erl` only exists for `iex`, not for `mix` or `elixir`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **`ERL_AFLAGS += -pa "<ebin>" -s iridis_helper start`; original value saved in `IRIDIS_RUNTIME_ERL_AFLAGS` and restored by the helper at boot; modules preloaded in `start/0`; channel variables unset after reading** | One `-s` call at boot (< 1 ms); nothing later | One mechanism for every launch type and OS; same as A-11, so one injection convention in the IDE | Cache paths with spaces work | A project that purges loaded modules (none known); a VM the user's code spawns before boot completes would inherit the flags (the helper ignores starts without channel variables) |
| `ELIXIR_ERL_OPTIONS` `-pa` + `-s` (spec text) | Same | Survives pruning too (the `-s` preload would save it), but breaks on paths with spaces on Unix and on cmd metacharacters on Windows; does not reach plain `erl` | Fails for users with spaces in their cache path | — |
| `iex --erl "…"` | Same | Only `iex`; `mix phx.server` and `mix run` need another path anyway | — | — |
| Add a path dependency to the project | — | Violates "not added to the user's dependencies" | — | Ends up in releases |

## Decision
`ide_runtime::helper::instrument(spec, dist, channel_env)` (or
`RuntimeListener::instrument`) appends the flags to the `ERL_AFLAGS` the VM would inherit
(`effective_erl_aflags`: the spec's own value, else the IDE's environment), sets
`IRIDIS_RUNTIME_ERL_AFLAGS` to `1<original>` or `0`, and sets `IRIDIS_RUNTIME_PORT` /
`IRIDIS_RUNTIME_TOKEN`. At boot `iridis_helper:start/0` restores `ERL_AFLAGS`, reads and
unsets the channel variables, preloads its modules and spawns the connection process; it
never raises, so a failure leaves the VM running uninstrumented with one line on
standard_error saying why (RT-01 shows the line, or `AttachError::NotConnected` on the host
after the accept timeout).

## Reasoning
Performance is equal across the options. Developer experience decides: one mechanism that
works for every launch type, every OS and any path, shared with A-11.

## Consequences
Proposed spec §8.8.1 edit: "Loaded via `-pa` and started via `-s`, passed through
`ERL_AFLAGS` (parsed by erlexec on every OS; the helper preloads its modules at boot, before
Mix prunes code paths, and restores the original `ERL_AFLAGS`)". VMs the user's code starts
see the user's own `ERL_AFLAGS` and no channel variables.

## How to overrule
Switching to `ELIXIR_ERL_OPTIONS` changes only `injection_env` in `launch.rs` (and needs a
quoting strategy per OS); the helper's preload and restore stay.
