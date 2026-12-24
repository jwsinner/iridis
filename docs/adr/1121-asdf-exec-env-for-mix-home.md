# 1121 — The asdf Elixir plugin's `exec-env` is applied to the toolchain's children

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (IEX-01) · **Related:** ADRs 0111, 0131, 1081

## Context
asdf runs a plugin's `bin/exec-env` before every shim call, with `ASDF_INSTALL_TYPE`,
`ASDF_INSTALL_VERSION` and `ASDF_INSTALL_PATH` set. asdf-elixir's script (read for this
decision, 9 lines) sets `MIX_HOME` to `$ASDF_INSTALL_PATH/.mix` and `MIX_ARCHIVES` to
`$MIX_HOME/archives`, each only when unset or empty. So `mix local.hex` from a terminal
puts Hex under the install. Iridis resolves the install's real `mix` and runs it
directly, without the shim. Its Mix home was therefore `~/.mix`, with no Hex: "Shall I
install Hex?", then a failed job (intellij-elixir #1507, #1912).

## Decision
When a **trusted** resolution finds `elixir` under `<asdf data>/installs/elixir/<version>/`
and the plugin has `bin/exec-env`, Iridis sources the script in
`bash --noprofile --norc` with the environment the toolchain's children would get, plus
asdf's three variables and stdin closed. It then dumps the environment (NUL-separated, after
a marker) and adds to `Toolchain.env` the variables the script set or changed. The shell's
own variables, asdf's and `PATH` are never taken. A user's own `MIX_HOME` therefore wins,
as with asdf. A failure gives a warning ("asdf's Elixir plugin environment could not be
read"), and the resolution goes on without it. Untrusted projects run nothing (G9): the
script is plugin code.

Cost: one `bash` per resolution, 1.6 ms on the dev machine (50 runs, twice; `/bin/true`
0.44 ms; load average 2.35).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Source the plugin's script, keep what it changed** | 1.6 ms per resolution | Hex, rebar and archives as in the terminal, for any plugin version | — | Runs plugin code: trusted only |
| B. Hard-code `MIX_HOME=<install>/.mix` | Free | Breaks if the plugin changes, or for forks | — | Silent divergence |
| C. Run through the asdf shim | A shim (bash + asdf) per Mix call, 30–80 ms | Same as A | — | Every job pays it |
| D. Nothing | — | Missing Hex under asdf | — | — |

## Tests
`crates/ide-mix/src/toolchain/tests.rs::asdf_exec_env_gives_children_the_versions_mix_home`
(a fake asdf data dir in a scratch HOME): on main `MIX_HOME` was unset (left `None`);
now `<install>/.mix`, a user's `MIX_HOME` kept, nothing spawned when untrusted.
`exec_env::tests::parses_nul_separated_values_with_newlines_and_equals`.
