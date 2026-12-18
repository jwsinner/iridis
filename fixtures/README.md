# Fixtures

Spec §11.1 and ticket A-03. `manifest.toml` lists every fixture a test, benchmark or budget
names: kind, source, pin, licence, size, how it's produced and which budgets use it.
Protected path (tickets §3.6): changes go through the lead agent.

| Kind | Where | Fixtures |
|---|---|---|
| committed | this directory | `library`, `parse`, `phoenix`, `otp`, `umbrella`, `distributed`, `packages`, `faults` |
| git (real projects, deps fetched) | the cache | `phoenix-with-deps` (hexpm), `umbrella-with-deps` (elixir-ls) |
| generated files | the cache, or in memory | `parse-3k`, `large-file-10k`, `large-file` (50k lines), `large-file-200k` |
| generated tree | the cache | `path-platform` |
| harness | made by `perf-e2e` | `empty`, `e2e-suite` |

## Fetching

```sh
cargo xtask fixtures fetch                      # everything not committed (~30 s, ~225 MB)
cargo xtask fixtures fetch phoenix-with-deps    # one fixture
cargo xtask fixtures list                       # what is here
cargo xtask fixtures verify                     # offline check against the pins
cargo xtask fixtures path phoenix-with-deps     # print its directory
cargo xtask fixtures licences                   # licences of the projects' deps
```

- **Cache:** `$IRIDIS_FIXTURES_DIR`, else `<cargo target dir>/fixtures` (ADR 0181). Set
  `IRIDIS_FIXTURES_DIR` to share one cache between worktrees; for `cargo xtask bench instr`
  in the Valgrind container it must then be under the workspace or the target directory
  (the only mounts).
- **Pins (ADR 0180):** each project is fetched at an exact commit (`git fetch --depth 1
  origin <commit>`, then `HEAD` is checked), its `mix.lock` must match a pinned SHA-256,
  `mix deps.get --check-locked` runs with a pinned Elixir/OTP (from
  `~/.local/iridis-toolchains`, or `$IRIDIS_TOOLCHAINS`; else `elixir` on `PATH` with a
  warning) and Hex in an isolated `MIX_HOME`/`HEX_HOME` under the cache, and the fetched
  `deps/` must match a pinned digest (SHA-256 over every file's path and SHA-256, `.git`
  directories excluded). Hex itself checks every package against the lock's checksums.
- **What runs:** `git`, `mix local.hex` and `mix deps.get`. Mix evaluates the project's
  and its deps' `mix.exs` (and config) to do that; nothing is compiled and no project task
  runs. Inherited `MIX_*`/`HEX_*` variables (API keys included) are not passed on.
- **Idempotent, offline once fetched:** a fixture whose stamp (`<cache>/<name>.stamp`,
  written last) matches the manifest is verified locally and left alone. Each fetch is
  assembled in a temporary directory and renamed into place, under a per-fixture lock.
- **Not compiled:** no `_build/`. Benchmarks that need compiled output must say so and
  compile a copy.

## In benchmarks and tests

`support/fixture_paths.rs` (std-only, include it with `#[path]`) finds fetched fixtures and
skips with a message when they are absent:

```rust
#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

let Some(root) = fixture_paths::project_or_skip("phoenix-with-deps") else { return };
```

`support/elixir_gen.rs` (std-only) generates the large files in memory, identical to the
fetched ones: `elixir_gen::generate(&elixir_gen::LARGE_FILE)`. Its output is pinned by
SHA-256 in the manifest (checked by `cargo test -p xtask`); `crates/ide-index/tests/
fixtures_gen.rs` checks that every generated file parses without an error or missing node
in tree-sitter-elixir and that the cold scanner agrees with tree-sitter on it.

## Changing a pin

Edit the fixture's `commit` (and `lock_sha256`) in `manifest.toml`, run `cargo xtask
fixtures fetch <name>`: it fails with the new `deps/` digest and keeps the fetch for
inspection; put the digest in the manifest, review the deps' licences (`cargo xtask
fixtures licences <name>`), update `size` and `deps_licences`, and record the change.
