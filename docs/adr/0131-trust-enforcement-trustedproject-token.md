# 0131 — Enforcing "untrusted runs nothing": the `TrustedProject` token and the unified `Trust`

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-01/C-02, under spec §13.0 (lead agent reviews) · **Tickets:** C-01, C-02 (and C-04–C-08, D, E, which build on it)

## Context
Spec §9.2 and G9: for an untrusted project nothing executes (version managers, Expert,
formatter, probe, Mix tasks, tests, runtime). A-08 introduced `ide_mix::Trust` as a plain
`Copy` enum (`Untrusted`/`Trusted`) that any caller could set; ADR 0011 makes `ide-proc`'s
`Supervisor` the only spawner and its audit log the record of every spawn. Revoking trust
must stop the project's owned processes.

## Research
- Who spawns today: `ide-mix::resolve` (version manager, `elixir -e` probe, login shell),
  `ide-lsp` (Expert through `ExpertLauncher`), `ide-exunit` (`mix test`, formatter
  compile), `ide-runtime` (via commands from `Toolchain::command`), the new project probe.
  All of them start from an `ide_mix::Toolchain` or, for Expert, check `tc.trust`.
- Rust can make a capability unforgeable: a type with private fields and no public
  constructor can only come from the module that defines it.
- `ide_proc::Supervisor::spawn` is public and must stay so (the GUI's terminal, tests);
  enforcement therefore lives in the APIs that turn a project into a command line, not in
  `ide-proc`.
- The status-bar probe (`toolchain::probe_elixir`, A-04) and the formatter/helper builds
  run the user's toolchain with no project at all.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Capability token `TrustedProject` (issued only by `TrustStore`), carried by `Trust::Trusted(token)`; `Toolchain::command` returns `None` unless the toolchain may run; project-scoped entry points require `Toolchain::trusted_for(root)` or the token; revocation flips a shared flag** | One atomic load per check | Wrong use does not compile or gets `None`; tests get tokens from `TrustStore::in_memory()` | Revoke is immediate everywhere | `NoProject` is a deliberate escape hatch for the IDE's own work |
| Boolean `Trust` checked by each caller (A-08 as is) | Same | Easy to forget a check | — | One missed check breaks G9 silently |
| Gate in `ide-proc` (per-spawn project tag) | Same | `ide-proc` would need to know about projects (layering) | — | Terminal and IDE-internal spawns need exemptions anyway |

## Decision
- `ide_mix::trust::TrustedProject`: `Arc` of `{root, revoked: AtomicBool, runs}`; no public
  constructor; `root`, `is_valid`, `check`, `covers(path)`, `spawn`/`spawn_pty` (refused
  without even attempting once revoked; records the run), `note_run`, `runs`.
- `ide_mix::Trust` becomes `Untrusted | Trusted(TrustedProject) | NoProject` (no longer
  `Copy`). `resolve` computes the effective trust: a token that does not cover the
  project or was revoked, or `NoProject` with a project root, becomes `Untrusted`.
  `Request::trusted(&token)`, `Request::untrusted(root)`, `Request::no_project()`.
- `Toolchain::command` returns `None` when the toolchain may not run (untrusted, revoked):
  every Mix, test, formatter and runtime command built from a toolchain is gated without
  touching those crates. `Toolchain::trusted_for(path)` returns the token for
  project-scoped operations. `resolve` spawns through the token.
- `ide-lsp`: `Session::start` requires `tc.trusted_for(root)`; `ExpertLauncher` spawns
  (and restarts) Expert through the token, so a revoked project's Expert is listed for
  stopping and never restarted. `project::probe::run` takes the token and refuses a
  toolchain not resolved trusted for that root.
- `TrustStore::revoke(path) -> Revocation { root, runs }`; `Revocation::to_stop(&audit)`
  lists running jobs started through the grant **or** whose cwd is inside the root (so a
  process started by a crate that does not yet spawn through the token is still found).
  The caller stops those run IDs through the `OwnedProcess` handles it holds.
- `Trust::NoProject`: resolution without a project, for the status-bar probe, compiling
  the IDE's own formatter/helper and tests. Documented as never to be paired with a
  project directory.

## Reasoning
Performance: checks are an atomic load; no extra process or lookup on any path.
Developer experience: the type system carries the rule (G9 test: there is simply no way
to call the probe or start Expert without a token), and tests across crates obtain tokens
the same way the IDE does. UI polish: revocation takes effect at once for every holder.

## Consequences
- Follow-ups for the lead agent: (1) `ide-exunit::ExUnitRunner::start` and the runtime
  launch should check `toolchain.trusted_for(cwd)` and spawn through the token instead of
  accepting `NoProject` toolchains (today their only callers are their tests, which use
  `NoProject`); (2) **the GUI's status-bar `probe_elixir` call (A-04) runs `elixir -e`
  when a folder opens, before any trust decision: a G9 violation in the current demo.**
  The GUI must switch to `resolve(Request::untrusted(root))` until the project is trusted
  (crates/ide-mix/README.md).
- `Trust` is no longer `Copy`/`==`-comparable to unit variants; callers in `ide-lsp`,
  `ide-exunit` and `ide-runtime` tests were updated.

## How to overrule
Return to a boolean `Trust`: replace `Trusted(token)` by `Trusted`, delete
`TrustedProject::spawn` uses (ide-lsp launcher, resolve, probe); revocation would then
need its own process bookkeeping in the GUI.
