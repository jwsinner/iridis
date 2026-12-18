# 0133 — Project probe: embedded module compiled once per toolchain, JSON schema 1, errors as file mode

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-01/C-02, under spec §13.0 (lead agent reviews) · **Tickets:** C-02

## Context
Spec §8.4: "a small script shipped with the IDE, run with the project's `elixir` in
trusted projects", evaluating `mix.exs` via `Mix.Project.in_project` without compiling or
starting the application, writing JSON to a file passed as an argument (so stdout noise
cannot corrupt it), standard library only; it reports apps, source paths, deps as Mix sees
them, build path and environments. To decide: how it is shipped and run, the schema and
its versioning, timeouts and error states.

## Research
Measured on the dev machine (Linux x86_64), best of 5–7 runs, library fixture:

| Elixir/OTP | `elixir -e ''` | minimal `in_project` via `-e` | `elixir probe.exs` | cached beam (`-pa`) |
|---|---|---|---|---|
| 1.20.5 / 29.2 | 147 ms | 273 ms | 324 ms | 281 ms |
| 1.20.5 / 28.5 | 149 ms | 281 ms | 344 ms | — |
| 1.19.7 / 28.5 | 159 ms | 282 ms | 347 ms | — |
| 1.19.7 / 27.3 | 156 ms | 281 ms | 339 ms | — |

- The floor is VM boot plus Mix start plus compiling `mix.exs` (the compiler's first use
  ≈ 110 ms; any `defmodule` pays it). A script costs ≈ 45–60 ms more than that floor
  (expanding and compiling the script itself); a script of closures without `defmodule`
  costs the same as a module (measured, 324 ms both). Loading a precompiled beam removes it.
- Beams compiled by Elixir depend on the Elixir minor and OTP major (ADR 0092 compiles
  the ExUnit formatter per toolchain for that reason).
- `ide-proc`'s `wait_timeout` polls with backoff to 32 ms, adding ≈ 16 ms on average to a
  short command; waiting for stdout EOF instead returns at exit. With that change
  `probe.time` went from 368 ms to 335 ms (script) and 293 ms (cached beam), the latter
  ≈ 12 ms above the shell measurement.
- `Mix.Project.in_project/3` loads `mix.exs` with `Code.compile_file` in memory; it
  writes nothing (verified: project trees byte-identical, `_build` not created).
  `Mix.Project.apps_paths/0` lists umbrella children; `in_project` per child gives each
  child's config. Config files are not evaluated (no `loadconfig`).
- `JSON` (stdlib) exists in every cell (ADR 0050).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Module source embedded (`include_str!`), installed content-addressed in the cache; first run per (Elixir minor, OTP major) compiles it in memory, saves the beam and runs it; later runs `elixir -pa <ebin> -e IridisProjectProbe.main(...)`; a damaged beam is deleted and recompiled once** | 293 ms warm (≈ 12 ms above floor); first run 340–355 ms | No build step, no committed beams; readable source; runnable by hand with `elixir -r` | Re-probes after a save return sooner | Two code paths (first run, cached), both tested |
| `elixir probe.exs` every time | ≈ 335 ms (+14%) | Simplest | — | — |
| Committed beams (as ADR 0106) | Same as bold | Needs a check job per Elixir minor; Elixir beams are minor-specific | — | Beams go stale across Elixir releases |
| `elixir -e <whole script>` | Same as script | Shell quoting of a long program through `elixir.bat` | — | Fragile on Windows |
| Read stdout instead of a file | — | — | — | Spec says file; `mix.exs` output can corrupt stdout |

| Schema | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **One JSON object, `"schema": 1`; additive fields keep the number (Rust ignores unknown fields); any other change bumps it and the script's file name; `ok: false` carries `error {kind, message, detail}`** | Trivial | Typed `serde` structs on the Rust side, golden files on both sides | Errors have a message and raw detail | — |
| Unversioned | — | Silent misreads after a change | — | — |

## Decision
- **Shipping and run:** as in the bold row. Source: `crates/ide-mix/elixir/project_probe.ex`
  (`mix format`ted, standard library only). Cache: `$XDG_CACHE_HOME/iridis/probe`,
  `~/Library/Caches/Iridis/probe`, `%LOCALAPPDATA%\Iridis\cache\probe`; source
  `project_probe-s1-<fnv64>.ex`, beams in `ebin-s1-<fnv64>-elixir-<M.m>-otp-<N>/`, output
  `out-<pid>-<n>.json` (deleted after reading). The `-e` code avoids `"%!^&|<>` (cmd.exe).
  Spawned through the `TrustedProject` token (ADR 0131), cwd = root, `MIX_ENV` per request
  (default `dev`), stdin null, output capped at 1 MiB and kept only for error detail.
- **Schema 1 fields:** `schema`, `ok`, `elixir`, `otp`, `eval_us`; on success `root`,
  `mix_env`, `project_module`, `umbrella`, `apps_path`, `apps[] {name, path (relative to
  root), version, elixirc_paths, erlc_paths, test_paths, deps[]}`, `build_path`,
  `deps_path`, `lockfile`, `config_path` (relative to the root when inside it),
  `environments` (probed env plus `config/<env>.exs` names), `preferred_envs` (`cli/0`
  and `preferred_cli_env`), `root_deps` (umbrella root's own deps). Deps: `{name,
  requirement, options}`; options `only`, `runtime`, `optional`, `in_umbrella`,
  `override`, `path`, `git`, `github` as plain JSON; any other option as `{"expr":
  "<inspect>"}`; malformed entries `{"invalid": "<inspect>"}` (reported as warnings).
- **Errors** (`ProbeError`): `Untrusted`, `NoElixir`, `Install`, `Spawn`, `TimedOut`
  (default 30 s; the tree is stopped), `NoResult {exit, output}` (for example
  `System.halt` in `mix.exs`), `Malformed`, `Schema(n)`, `Project {kind, message,
  detail}` (`mix.exs` raised, threw, exited, or no `mix.exs`). The caller turns any of
  them into fallback file mode: `ProjectModel::into_file_mode(err)` keeps the provisional
  apps and records the reason for the UI.
- **`run::capture`** (all short toolchain commands in `ide-mix`) waits on stdout EOF, then
  collects the exit.

## Reasoning
Performance first: the cached beam brings the probe within ≈ 12 ms of the measured floor
for this design (VM + Mix + `mix.exs` compile); the stdout-EOF wait removes polling
latency for every short command. Developer experience: no build step, no committed
binaries, typed schema with golden tests on both sides, a module anyone can run by hand.
UI polish: every failure has a human message and raw detail, and file mode keeps the
provisional apps visible.

## Consequences
`probe.time` is recorded per cell in `docs/perf/c-02-probe.md` (not a budget). Old cache
directories are left in place (pruning: later ticket, with the formatter cache). A future
schema 2 must update the golden files and `SCHEMA`.

## How to overrule
Script mode: replace `Attempt::run`'s first two arms with `elixir <source> <out>` (and add
a `main` call at the end of the module file); everything else stays.
