# 1080 — Expert 0.2.6 runs with a hosts-file-only resolver, so it never fetches or locks the project's dependencies

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch I, under spec §13.0 · **Tickets:** hardening I (EXP-01) · **Related:** ADRs 0050, 0081, 0082, 0311, 1081

## Context
Expert 0.2.6, the pinned release (ADR 0050), changes the user's tracked files. On every
engine start (the first open, each crash restart, Restart Expert), when `hex.pm` resolves,
it runs `mix local.hex --force --if-missing`, `mix local.rebar --force --if-missing` and
`mix deps.get` in the project, against the project's own `deps/` and `mix.lock`
(expert-lsp/expert#1066). A `mix.exs` that is ahead of its lock (after a pull, a branch
switch, a hand edit, or Iridis's own Add Dependency) gets its new dependencies resolved,
locked and fetched without the user asking. Git shows lock changes nobody made.

Knock-on: during Add Dependency (`ide-hex`'s `DepTransaction`), Expert can write the lock
first. The transaction's Restore then sees a lock "changed elsewhere" and refuses, as
designed (it restores only what it wrote).

ADRs 0082 and 0311 assumed Expert's `deps.get` was harmless ("the second finds nothing to
do"). That holds only when the lock and `deps/` already match `mix.exs`.

## Research
- **Expert 0.2.6 source** (the engine's source ships in the release:
  `lib/xp_expert-0.2.6/priv/engine_source/apps`):
  - `Engine.Build.Project.do_compile/4` calls `prepare_for_project_build/1` on the initial
    build. That runs the three tasks only `if Internet.connected_to_internet?()`, else it
    logs "Could not connect to hex.pm, dependencies will not be fetched".
    `Engine.Mix.ensure_hex_and_rebar/0` (after each build) has the same gate.
  - `Forge.Internet.connected_to_internet?/0` is `:inet.gethostbyname(~c"hex.pm", :inet)`
    with a 5 s limit. Nothing else.
  - The project config overrides only `build_path` (`Mix.ProjectStack.post_config`), so
    `deps_path` and `lockfile` are the user's.
  - The manager starts the engine with its own environment minus a scrub list
    (`Expert.Port`: `ELIXIR_ERL_OPTIONS`, `ERL_AFLAGS`, `ERL_FLAGS`, `ERL_LIBS`, `MIX_HOME`,
    `MIX_ENV`, ...). `ERL_INETRC` is not on it, so it reaches the engine.
  - No setting turns it off: `autoFetchDependencies` covers the separate "fetch deps?"
    prompt path, which has the same gate.
- **Upstream fix:** expert-lsp/expert PR 1067, "fix: stop changing user deps files", merged
  2026-12-16. Expert then fetches into its own workspace (`.expert/`) and copies the lock.
  Releases checked 2026-12-24 (`gh api repos/expert-lsp/expert/releases`): only `nightly`
  (2026-12-24) has it; the newest stable is still v0.2.6 (2026-12-08).
- **Erlang's resolver** reads the file named by `ERL_INETRC` at boot (`inet_config`). With
  `{lookup, [file]}.` names come from the hosts file only. Probed here with OTP 29.2:
  `inet:gethostbyname("hex.pm", inet)` → `{error,nxdomain}`, `"localhost"` →
  `{ok, …127.0.0.1…}`, `inet_db:res_option(lookup)` → `[file]` (without the file:
  `[native]`). Expert's nodes are named `…@127.0.0.1` and use their own EPMD module, so
  distribution needs no lookup.
- **`HEX_OFFLINE=1` alone does not help:** `hex.pm` still resolves, so `deps.get` runs.
  Offline Hex resolves from its cached registry and unpacks cached packages, so it can
  still write `mix.lock` and `deps/`; git and path dependencies ignore it.
- **`MIX_DEPS_PATH`** moves `deps/` but not the lock (there is no `MIX_LOCKFILE` in Elixir
  1.20.5's Mix; only `MIX_DEPS_PATH` is read in `Mix.Project.deps_path/1`). An empty
  redirected `deps/` would also leave the engine with nothing to compile against.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `ERL_INETRC` → a file with `{lookup, [file]}.` for Expert's process (and so its engine)** | Saves the 3 Mix tasks and a DNS lookup per engine start | The lock and `deps/` change only when the user fetches (Iridis's Fetch Dependencies, a terminal). Expert on a project with unfetched deps reports Mix's "unchecked dependencies" until they are fetched | — | Expert's own network features stop: Hex package and version completion in `mix.exs`. Compile-time code in the engine that needs DNS fails (rare: `rustler_precompiled` downloads only when its cache is empty). A hosts file that lists `hex.pm` defeats it |
| B. `HEX_OFFLINE=1` for Expert | — | Does not stop the writes (above) | — | — |
| C. `MIX_DEPS_PATH` to a private folder | Full deps fetch and compile per project | Lock still written; engine has no deps until fetched | — | — |
| D. Pin the nightly with PR 1067 | — | Fixes it upstream's way | — | Unsigned, unversioned, changes daily; no checksum to pin (ADR 0081); breaks the download-with-consent model |
| E. Detect the write and warn | — | The user learns after the fact; Add Dependency's Restore still refuses | A notice nobody wants | Races the user's own edits |

## Decision
A. Every Expert spawn (`ExpertLauncher::launch`) sets `ERL_INETRC` to `<Expert cache
root>/iridis-inetrc`, written once (atomically; rewritten if its content differs) with:

```erlang
%% Written by Iridis (ADR 1080): no DNS for Expert.
{lookup, [file]}.
```

If the file cannot be written, Expert is not started (`Failure::Spawn` with the reason):
starting it unprotected would let it write the user's files. The user's own `ERL_INETRC`
is never passed to Expert (ADR 1081). Mix jobs, tests and terminals are unchanged.

The pinned version stays 0.2.6. Its licence (Apache-2.0), download with consent and
checksum (ADR 0081) are unchanged.

**When to bump:** at the first stable Expert release after 0.2.6 that contains PR 1067.
Before changing `capabilities/matrix.toml`:
1. run `crates/ide-lsp/tests/expert.rs::expert_leaves_deps_and_lock_alone` with the new
   build and with `ERL_INETRC` removed from `launch.rs`: it must still pass (the fix
   upstream), and the full gated suite must pass with it;
2. then drop `ERL_INETRC` (Expert regains Hex completion in `mix.exs`), or keep it if the
   new release still fetches on every start and that cost matters;
3. record the result in a new ADR that supersedes this one.

## Evidence
`expert_leaves_deps_and_lock_alone` (gated, `IRIDIS_EXPERT_TESTS=1`, `HEX_OFFLINE=1`):
a project whose `mix.exs` names a git dependency (a local bare repo in the test's temp
folder, no network) that its `mix.lock` (`%{}`) lacks. Expert starts, its first
"Building" progress ends, then the test checks the lock byte for byte and that `deps/` has
nothing. Linux, Elixir 1.20.5 / OTP 29.2: passes; the first build ends 2.2 s after start;
Expert's log in `.expert/` has "Could not connect to hex.pm, dependencies will not be fetched".
The whole gated suite (7 tests) passes with the change.

The same test with `ERL_INETRC` disabled was not run here (the agent's sandbox refused
to run Expert unmitigated). The source reading above shows it fails on 0.2.6 when `hex.pm`
resolves, as it does on this host (`getent hosts hex.pm` answers). To see it fail:
comment out the `spec.env("ERL_INETRC", …)` line and run
`IRIDIS_EXPERT_TESTS=1 HEX_OFFLINE=1 cargo test --release -p ide-lsp --test expert -- --test-threads=1 expert_leaves`.

## Consequences
- Projects whose deps are not fetched get no Expert features until they are. The status
  bar and Problems show Mix's "unchecked dependencies" error. Iridis's Fetch Dependencies
  (C-08 warm-on-open, ide-hex) does the fetch, with the user's consent.
- Hex package and version completion inside `mix.exs` deps lists (Expert's
  `CodeIntelligence.Hex`) returns nothing.
- A known limitation lists both until the bump.

## How to overrule
Delete the `ERL_INETRC` block in `crates/ide-lsp/src/launch.rs` (`no_dns_inetrc`).
