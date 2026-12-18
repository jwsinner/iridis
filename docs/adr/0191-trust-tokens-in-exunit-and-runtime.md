# 0191 — Trust tokens required by ide-exunit and ide-runtime spawning entry points

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-01 GUI lane, under spec §13.0 (lead agent reviews) · **Tickets:** C-01 (follow-up 1 of ADR 0131)

## Context
ADR 0131 left two follow-ups for the crates that run project code outside ide-mix and
ide-lsp: `ExUnitRunner::start` and the runtime-helper launch should require the project's
`TrustedProject` and spawn through it, instead of accepting any toolchain. Spec §9.2: Mix
tasks, tests and runtime sessions need trust; revoking trust stops the project's owned
processes, so those runs must be recorded under the grant.

## Research
- `ExUnitRunner::start` built `mix test` from `Toolchain::command` (which is `None` for an
  untrusted toolchain), but accepted a `NoProject` toolchain for any directory and spawned
  through the bare `Supervisor`, so revocation could not list the run by grant. Its only
  callers were its own tests (`NoProject`).
- `FormatterCache::ensure` (called by `prepare` and `start`) built the `elixirc` command with
  `Toolchain::apply_env(CommandSpec::new(...))`, **not** `Toolchain::command`, so it ran even
  for an **untrusted** toolchain whose versions were known from files. The path was the
  resolved `elixirc`, possibly a version-manager shim reading the project's `.tool-versions`.
  That was a G9 hole.
- ide-runtime has no spawning entry point: `RuntimeListener::instrument` returns a
  `CommandSpec` that the caller spawns. Its tests spawned through a bare supervisor. Only
  `ide-mix` defines `TrustedProject`, and ide-mix does not depend on ide-runtime, so
  ide-runtime → ide-mix adds no cycle. ide-mix was already a dev-dependency, so no new crate
  enters `Cargo.lock`. ide-proc can't carry the rule (layering, ADR 0131).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **exunit: `start` requires `toolchain.trusted_for(&request.cwd)` and spawns through the token; `ensure` refuses a toolchain that may not run and spawns trusted compiles through the token. runtime: new `RuntimeListener::launch(sup, &TrustedProject, cwd, spec, dist)`, the crate's only spawning API** | One atomic load and a canonicalize per start | Misuse returns `Untrusted` before any work; runs are listed by `Revocation::to_stop` | Revoking stops tests and VMs too | ide-runtime (hot) gains a dependency on ide-mix |
| runtime takes `&Toolchain` and calls `trusted_for(cwd)` | Same | Symmetric with exunit | — | The caller also needs the spec from that toolchain, so it is redundant |
| Leave enforcement to callers (the GUI) | Same | One missed check breaks G9 | — | The `ensure` hole stays |

## Decision
As in the bold row:
- `ide_exunit::StartError::Untrusted` and `PrepareError::Untrusted`. `start` checks first,
  before compiling or binding anything. `ensure` returns `Untrusted` for a toolchain that may
  not run, even when the formatter is cached (it would only be loaded into that toolchain's
  runs). A `NoProject` toolchain may still compile the IDE's own formatter (ADR 0131).
- `ide_runtime::helper::LaunchError::{Untrusted, Inject, Io}` and `RuntimeListener::launch`.
  `instrument` stays public as a pure spec transformer, documented as "start the result only
  through `launch` or a `TrustedProject`".
- Tests get tokens from `TrustStore::in_memory()`, as the IDE gets them from its file store.
  The ExUnit tests trust the scratch directory that holds every test project. New tests
  without Elixir cover untrusted, `NoProject`, foreign-root and revoked tokens, and assert
  0 spawn attempts.

## Reasoning
Performance: the checks are an atomic load and a path comparison on paths that are already
slow (process spawns). Developer experience: the crates enforce the rule themselves, with the
same token API as ide-mix and ide-lsp, and the hole in `ensure` is closed where it was.
UI polish: a revoked project's test runs and runtime VMs are listed and stopped with
everything else.

## Consequences
ide-runtime depends on ide-mix (normal dependency, previously dev-only). Callers of
`ExUnitRunner::start` must resolve with `Request::trusted(&token)`. GUI call sites: the
formatter `prepare` in `services::Pipeline` already uses the trusted toolchain. No GUI code
starts test runs or runtime sessions yet.

## How to overrule
Accept `NoProject` again: remove the `trusted_for` check in `runner.rs` and the `may_run`
check in `formatter.rs`. Drop `launch` and the ide-mix dependency from ide-runtime.
