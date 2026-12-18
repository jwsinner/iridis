# 0092 — ExUnit formatter: compiled per toolchain on first use, loaded through ERL_AFLAGS and a boot hook

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11, under spec §13.0 (lead agent reviews) · **Tickets:** A-11  
**Spec deviation:** spec §8.7 and ticket A-11 say "put on the code path via
`ELIXIR_ERL_OPTIONS` (`-pa`)". This record replaces that with `ERL_AFLAGS` plus a boot hook;
proposed spec edit at the end.

## Context
The formatter is Elixir code that must run inside the user's `mix test` VM without any
change to the project (no dependency, no file written). It must match the VM's Elixir
version (beams compiled by a newer OTP do not load on an older one; Elixir's internals
differ by minor), work on Linux, macOS and Windows, and survive whatever the project's VM
does (spawn other VMs, prune code paths).

## Research
- **Mix prunes code paths.** `mix compile` (run by `mix test`) prunes the code path to the
  project's dependencies (`prune_code_paths`, default true, Elixir ≥ 1.15); its docs say
  this removes `-pa`/`-pz` and `ERL_LIBS` paths. Verified: with
  `ELIXIR_ERL_OPTIONS="-pa <dir>"`, `mix run -e 'Code.ensure_loaded(Mod)'` returns
  `{:error, :nofile}`; a plain `elixir` run loads it. So `-pa` alone never reaches ExUnit.
  Modules already *loaded* survive pruning.
- **`ELIXIR_ERL_OPTIONS` is expanded unquoted.** `bin/elixir` (1.19, 1.20) passes
  `$ELIXIR_ERL_OPTIONS` unquoted to `erl`: word-split and glob-expanded, so a path with a
  space (macOS/Windows user directories) breaks. `elixir.bat` substitutes
  `%ELIXIR_ERL_OPTIONS%` into a parenthesized `if` block, where `)` `&` `|` in the value are
  cmd syntax unless quoted.
- **`ERL_AFLAGS` is parsed by erlexec**, on every OS, before the command line: double quotes
  keep everything literal except `"` (backslashes included, so Windows paths need no
  escaping), single quotes likewise for `'`. Verified: `-pa "/tmp/a\b c"` →
  `"/tmp/a\\b c"`, `-pa "C:\Users\J S\x"` → `"C:\\Users\\J S\\x"`. Its flags come first on
  the command line, so `-s Mod start` runs before Elixir's `-s elixir start_cli`.
- **Environment inheritance.** Tests that start other VMs (`System.cmd("mix", …)`, `:peer`)
  inherit `ERL_AFLAGS` and the channel variables.
- **Compile cost.** `elixirc` of the four formatter files: ~0.4 s (1.20/OTP 29), once per
  toolchain; a cache hit is a few `stat` calls (~0.25 ms).

## Alternatives

### Where the beams come from

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Sources embedded in the IDE binary; compiled on first use with the project's own `elixirc` into `<cache>/elixir-M.m-otp-N-<source hash>/ebin`; `ExUnitRunner::prepare` to pre-warm** | First run with a new toolchain pays ~0.4 s once (or nothing if pre-warmed when the toolchain resolves); later runs nothing | Builds and CI need no Elixir; exactly the VM's compiler, so any patch release, any cell, even an out-of-window toolchain works; one file set to maintain | First test run may wait < 0.5 s | Needs a writable cache dir; concurrent IDEs handled with write-to-temp + rename |
| Precompiled per minor at IDE build time (`cargo xtask`), oldest OTP per minor, shipped in the bundle | No first-use cost | Every IDE build needs every Elixir minor × oldest OTP installed; Windows demo builds would need Elixir; per-platform bundle files | — | A patch release that changes internals breaks until the next IDE release |
| Formatter as a Hex dependency of the project | — | — | — | Violates "no change to the user's project" |

### How the VM loads it

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **`ERL_AFLAGS += -pa "<ebin>" -s Elixir.Iridis.ExUnit.Boot start`; the boot hook preloads the modules, unsets the channel variables and restores the original `ERL_AFLAGS`; `--formatter Iridis.ExUnitFormatter` on the command line** | One `-s` call at boot (< 1 ms); nothing per test | One mechanism on every OS; quoting handled by erlexec; spawned VMs see the user's environment unchanged | Paths with spaces just work | A project that itself prunes or purges loaded modules (none known) |
| `ELIXIR_ERL_OPTIONS -pa` (spec text) | Same | Does not work at all with Mix's pruning; unquoted expansion breaks on spaces; cmd parsing hazards on Windows | — | Silent loss of all events |
| `ELIXIR_ERL_OPTIONS -pa … -s …` (pruning fixed, quoting not) | Same | Two code paths (quote on Windows, refuse spaces on Unix) | Fails for users with spaces in their cache path | — |
| `mix test --no-prune-code-paths`-style flag | — | `mix test` rejects unknown switches; changes what the user's code can load | — | Different semantics from the user's own runs |

## Decision
- `formatter/lib` is the only source; `ide_exunit::formatter::SOURCES` embeds it.
  `FormatterCache::ensure` compiles it with the toolchain's `elixirc` (next to the resolved
  `elixir`) through `ide_proc::Supervisor`, in a private temp directory, writes a stamp file
  last, and renames the directory into place; key = Elixir major.minor + OTP major + FNV-1a
  hash of the sources. The default cache root is `$XDG_CACHE_HOME/iridis`,
  `~/Library/Caches/Iridis` or `%LOCALAPPDATA%\Iridis\cache`
  (`ide_exunit::default_cache_dir`), never the project.
- `injection_env` appends `-pa "<ebin>" -s Elixir.Iridis.ExUnit.Boot start` to the
  `ERL_AFLAGS` the run would inherit (double quotes, or single quotes if the path contains
  `"`; refuse if it contains both) and passes the original in `IRIDIS_EXUNIT_ERL_AFLAGS`
  (`1<value>` or `0` for unset). `Iridis.ExUnit.Boot.start/0` restores `ERL_AFLAGS`, reads
  and unsets `IRIDIS_EXUNIT_PORT`/`IRIDIS_EXUNIT_TOKEN`, preloads the formatter modules and
  starts the channel process; it never raises.
- The channel process connects at boot (so a project compile error is distinguishable from
  a VM that never started: ADR 0091), batches consecutive frames into one write (≤ 128
  frames / 256 KiB), blocks the formatter every 128 frames until written (bounded mailbox,
  framed-channel §8), and on any socket error or host DETACH discards all later frames:
  the tests and the console output continue unaffected (verified by
  `host_vanishing_does_not_fail_the_test_run`: exit 0, full console summary).

## Reasoning
Performance: no per-test cost beyond the events themselves; first-use compile is one-off
and can be hidden by `prepare`. Developer experience: nothing to build or ship per platform,
no Elixir needed to build Iridis, and the formatter always matches the VM exactly. The
spec's literal mechanism cannot work with Mix ≥ 1.15 (pruning), so the deviation is forced;
`ERL_AFLAGS` is the variable whose quoting is defined identically on all three OSes.

## Consequences
- Verified on Linux with all four cells (1.20/OTP 29, 1.20/OTP 28, 1.19/OTP 28,
  1.19/OTP 27), and on Windows (windows-2025, 1.20/OTP 29, through `elixir.bat`) by the
  CI `exunit-windows` job: the same seven integration tests pass, including cancel (14 ms)
  and host vanishing. macOS is not run yet (no macOS `exunit` job; the mechanism is the
  Unix one already verified on Linux).
- **Proposed spec edit (§8.7, first paragraph):** "It is put on the code path via
  `ERL_AFLAGS` (`-pa` plus a `-s` boot hook that loads it before Mix prunes code paths) and
  added with `mix test --formatter` …". Ticket A-11's scope line changes the same way.

## How to overrule
To ship precompiled beams instead, add an xtask that runs the same `elixirc` per cell and
point `FormatterCache` at the bundle directory; the injection is unchanged. Reverting to
`ELIXIR_ERL_OPTIONS` requires the boot hook anyway (pruning) and breaks paths with spaces on
Unix.
