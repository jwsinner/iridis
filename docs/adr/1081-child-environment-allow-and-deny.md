# 1081 — What a toolchain child and Expert inherit from the IDE's environment

**Status:** accepted. Lead, 2026-12-24: `MIX_EXS` moves to the removed list for Expert. A value left in the IDE's environment (from the shell that launched it) would point Expert at another project than the one open, and Iridis always opens the project by its folder.
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch I, under spec §13.0 · **Tickets:** hardening I (EXP-07) · **Related:** ADRs 0051, 0082, 0240, 0370, 0411, 1080

## Context
Every process Iridis starts inherits the IDE's environment, then `Toolchain::env` (PATH
with the resolved bin directories first, the version manager's variables) applies on top.
Started from a terminal, Iridis carries whatever the user's shell profile exports; started
from the dock it does not. Variables that redirect Erlang or Mix then give "works from the
terminal, not from the dock" or the reverse (catalogue EXP-07; expert-lsp/expert#664,
#211; elixir-lsp/elixir-ls#1120).

Until now only `SHELL` was removed, for Expert (ADR 0082).

## Research
- **`ERL_ROOTDIR`.** OTP's `erl` script (OTP 29.2, `bin/erl` lines 45–52) uses
  `$ERL_ROOTDIR` as its root when set, else finds its own. With
  `ERL_ROOTDIR=/nonexistent`, `elixir -e 'IO.puts(:ok)'` fails:
  `exec: /nonexistent/erts-17.1.3/bin/erlexec: not found`. With another OTP's root it
  fails the same way (the ERTS version differs). So the doctor's own runtime probe, every
  Mix job, test run, the probe and Expert's engine (whose `elixir` is the project's) failed.
  Measured on main: the gated test below fails in the doctor ("Elixir was found but did not
  run correctly", exit 127). OTP 27 and later find their own root (`find_rootdir`), so no
  supported toolchain needs the variable.
- **Expert 0.2.6's own scrub list** (`Expert.Port`, for the engine it starts):
  `ELIXIR_ERL_OPTIONS`, `ERL_AFLAGS`, `ERL_FLAGS`, `ERL_LIBS`, `ERL_ZFLAGS`, `ERLEXEC_DIR`,
  `RELEASE_ROOT`, `ROOTDIR`, `BINDIR`, `RELEASE_SYS_CONFIG`, `MIX_ARCHIVES`,
  `MIX_INSTALL_DIR`, `MIX_HOME`, `MIX_ENV`, `MIX_REBAR3`, `REBAR_CACHE_DIR`. Not on it:
  `ERL_ROOTDIR`, `MIX_BUILD_PATH`, `MIX_BUILD_ROOT`, `MIX_OS_*`, `MIX_PATH`, other
  `RELEASE_*`. The manager (the Burrito release) itself gets everything.
- **The manager** answered `initialize` here with `ERL_ROOTDIR`, `ERL_AFLAGS` or `ERL_LIBS`
  set (#664 was fixed upstream in May 2026), so on 0.2.6 the breakage is in the engine.
- **Parity for Mix.** A user's `MIX_HOME`, `HEX_HOME`, `HEX_OFFLINE`, `HEX_MIRROR`,
  `MIX_DEPS_PATH`, `ERL_LIBS`, `ERL_AFLAGS` are what `mix` in their terminal sees. Removing
  them from Iridis's Mix jobs would make the IDE disagree with the terminal (and lose Hex
  auth). Jobs already set `MIX_ENV` explicitly (ADR 0254, C-05).

## Decision
One policy in `ide-mix` (`child_env`), used by `Toolchain::apply_env` (and so
`Toolchain::command`: Mix jobs, tests, the probe, the formatter runner, run configurations
and trusted terminals), by the doctor's runtime probe and by Expert's launcher:

**Every toolchain child:** `ERL_ROOTDIR` is removed (`TOOLCHAIN_DENY`). Everything else is
inherited, as in a terminal. A version manager that sets it in `Toolchain::env` still wins.

**Expert** (manager and engine), removed from what it inherits:

| Removed | Why |
|---|---|
| `ERL_ROOTDIR`, `ROOTDIR`, `BINDIR`, `EMU`, `PROGNAME`, `ERLEXEC_DIR` | Redirect or describe another Erlang runtime |
| `ERL_LIBS`, `ERL_AFLAGS`, `ERL_FLAGS`, `ERL_ZFLAGS` | Would apply to Expert's own runtime (code paths, `-sname`, scheduler flags) |
| `ERL_INETRC` | Replaced by Iridis's own (ADR 1080) |
| `RELEASE_*` | A release shell's variables, read by Expert's release scripts |
| `MIX_*` except `MIX_DEPS_PATH`, `MIX_TARGET` (lead: `MIX_EXS` removed too) | `MIX_BUILD_PATH`/`MIX_BUILD_ROOT` would point Expert's builds at the user's `_build`; `MIX_OS_DEPS_COMPILE_PARTITION_COUNT` broke the engine build (#211); `MIX_PATH` adds code paths; `MIX_HOME`/`MIX_ENV` Expert replaces anyway |
| `HEX_API_KEY` | A secret Expert never needs |

Kept for Expert: `MIX_DEPS_PATH`, `MIX_TARGET` (they say what the project is:
Nerves projects need `MIX_TARGET`), all other `HEX_*` (`HEX_HOME`, `HEX_OFFLINE`,
`HEX_MIRROR`, `HEX_CACERTS_PATH`, proxies), `ELIXIR_ERL_OPTIONS` (ADR 0240 appends `+fnu`
to it; Expert scrubs it for the engine itself), locale, `HOME`, `PATH` (the toolchain's).

Order of operations in the spawn: the removals, then `Toolchain::env`, then ADR 0240's
locale variables, then `ERL_INETRC`, then `SHELL` removed.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Small deny list for all children (`ERL_ROOTDIR`), a stricter one for Expert** | Nothing measurable | Mix in the IDE matches the terminal; Expert is insulated from the user's runtime flags | — | A user who set `MIX_TARGET`-like intent in another `MIX_*` variable that Expert should see: none known |
| B. Clean environment (allow list only) for every child | — | Loses Hex auth, mirrors, proxies, user code paths; IDE and terminal disagree | — | Breaks corporate setups |
| C. Leave it to Expert's own scrub list | — | `ERL_ROOTDIR` kills the engine and every Mix job | — | — |

## Tests
- `ide-mix` `toolchain::tests::children_never_inherit_erl_rootdir`: fails on main
  (`get_env("ERL_ROOTDIR")` is `None`: inherited), passes now.
- `ide-mix` `child_env::tests::expert_policy`: the table above.
- `ide-lsp/tests/expert.rs::leaked_environment_does_not_reach_expert` (gated): with
  `ERL_ROOTDIR`, `ERL_LIBS`, `ERL_AFLAGS`, `MIX_OS_DEPS_COMPILE_PARTITION_COUNT`,
  `MIX_BUILD_PATH` and `RELEASE_ROOT` set in the IDE's environment, the doctor resolves,
  Expert answers definition (2.3 s after start) and nothing is built at `MIX_BUILD_PATH`.
  On main it fails at the doctor (exit 127, `erlexec: not found`).

## How to overrule
Edit the lists in `crates/ide-mix/src/child_env.rs`.
