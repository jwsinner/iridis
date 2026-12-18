# 0181 — Fetched fixtures: `cargo xtask fixtures`, cache in `<target>/fixtures`, pinned by commit, lock and deps digest

**Status:** accepted (lead agent reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-03 (fixture half), under spec §13.0 · **Tickets:** A-03

## Context
The real-world fixtures (ADR 0180) can't be committed (138 MB and 53 MB, other people's
code). They must be reproducible on any machine, verifiable, usable offline once fetched,
and must never run project code beyond `mix deps.get`. Benchmarks and examples need to find
them, including instruction-count benches, which run inside the `iridis-bench:valgrind`
container when the host has no Valgrind. That container mounts only the workspace and the
target directory (`xtask/src/perf/bench.rs`).

## Research
- **Where to keep them.** Measured total: 224 MB (both projects 191 MB, Hex package cache
  24 MB, Mix home with Hex 3 MB, generated files 7 MB). Three agent worktrees exist on the
  dev machine, disk is 96% full (19 GB free).
- **How to pin.** GitHub serves `git fetch --depth 1 origin <sha>` for any commit (2 s for
  hexpm, 18 MB pack); git verifies every object by hash, and `HEAD` can be compared to the
  pin. GitHub's tarballs (`codeload…/tar.gz/<sha>`) have the same content but their gzip
  bytes are not guaranteed stable, so a tarball SHA-256 can't be pinned reliably.
- **Is the deps tree deterministic?** Two cold fetches (empty `HEX_HOME`) produced
  identical file contents for every file outside `.git` (1,138 files for elixir-ls; 3,553
  for hexpm). Hex checks each tarball against the lock's outer checksum; git deps are
  pinned by `ref` in the lock. So one digest over `deps/` can be pinned.
- **Isolation.** `mix local.hex 2.8.0 --force` installs an exact Hex version (signature
  checked by Mix) into a fresh `MIX_HOME`; `HEX_HOME` keeps the package cache; inherited
  `HEX_API_KEY` and other `MIX_*`/`HEX_*` variables can be dropped. `mix deps.get
  --check-locked` fails if the lock would change.
- **What runs.** `mix deps.get` evaluates the project's `mix.exs` and config and each
  dep's `mix.exs`; nothing is compiled and no project task or alias runs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `<target>/fixtures`, `IRIDIS_FIXTURES_DIR` overrides** | Same files as any location; visible inside the Valgrind container, so instruction-count benches can read them | Per worktree (≈ 225 MB each, ≈ 30 s to fetch); `cargo clean` removes them; one variable shares a cache | — | Re-fetch after `cargo clean` needs the network |
| B. `$XDG_CACHE_HOME/iridis/fixtures` | Same | Shared across worktrees, survives `cargo clean` | — | Not mounted in the Valgrind container; concurrent worktrees with different pins fight over one directory |
| C. `fixtures/.cache/` (git-ignored) | Same | Shows up in repo-wide searches and walks of the Iridis checkout itself | — | Easy to commit by accident |
| D. Git submodules / vendored tarballs | — | Submodules don't fetch deps; vendoring puts 190 MB of third-party code in history | — | Licence exposure |

Pinning, same priorities: **git commit + `mix.lock` SHA-256 + `deps/` digest** (chosen)
vs a tarball SHA-256 (unstable compression) vs commit only (deps could drift with a
registry change or a moved git ref, unnoticed).

## Decision
Option A with the commit + lock + deps pins:

- `cargo xtask fixtures fetch [names] [--force]` (and `list`, `verify`, `path`,
  `licences`), driven by `fixtures/manifest.toml`.
- Cache `$IRIDIS_FIXTURES_DIR` or `<target>/fixtures`; benches and examples find it with
  `fixtures/support/fixture_paths.rs` (also from the executable's `CACHEDIR.TAG` ancestor,
  so it works inside the container) and skip with a message when a fixture is missing.
- Fetch: `git init`, `git fetch --depth 1 --no-tags origin <commit>`, detached checkout,
  `HEAD` must equal the pin; `mix.lock` SHA-256 must match; pinned Elixir/OTP from
  `~/.local/iridis-toolchains` (`$IRIDIS_TOOLCHAINS`), else `elixir` on `PATH` with a
  warning; Hex 2.8.0 in `<cache>/.mix-home`, packages in `<cache>/.hex-home`;
  `mix deps.get --check-locked`; the lock must be unchanged and `git status` clean; the
  `deps/` digest (SHA-256 over sorted `path\0sha256` lines, `.git` directories and Mix
  `.fetch` markers excluded) must match the pin. Assembled in `.tmp-<name>-<pid>` under a
  per-fixture lock file, renamed into place, stamp written last.
- Idempotent: a fixture whose stamp matches the manifest is re-verified offline (commit,
  clean tree, lock, deps digest: ≈ 0.3 s) and left alone.

## Reasoning
1. **Performance.** Location doesn't change the numbers, but A is the only one the
   instruction-count harness can see without changing the harness (a protected area), so
   fixture-backed instruction counts stay possible.
2. **Developer experience.** One command, ≈ 30 s cold, nothing to install beyond git and
   the toolchain we already use; a wrong or stale fixture is impossible to measure by
   accident because the stamp must match the manifest. Sharing across worktrees is one
   environment variable.
3. **UI polish.** —

## Consequences
- Every worktree that needs the fixtures fetches its own copy unless
  `IRIDIS_FIXTURES_DIR` is set; with it set outside the workspace, Docker-run instruction
  benches skip them.
- A registry-side change that alters a tarball would be caught (Hex checksum, then the
  digest); a force-pushed git dep ref would fail the fetch rather than drift.
- CI doesn't fetch fixtures yet; ADR 0184 proposes how.

## How to overrule
Change the default in `fixture_paths::cache_dir` (e.g. to option B) and, for instruction
counts, add that directory to the Valgrind container mounts in `xtask/src/perf/bench.rs`.
