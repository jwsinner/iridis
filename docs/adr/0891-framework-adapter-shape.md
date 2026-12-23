# 0891 — The first framework adapter's shape: activation by package, rules over the parsed tree, queries; no plugin system

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23, FW-01–FW-04 (shape only) · **Related:** ADRs 0710, 0890

## Context
C-23 is the first Phoenix/Ecto adapter and should be shaped so FW-01–FW-04 can generalise
it: activation by `mix.lock` package, declarative-ish DSL rules, no plugin system.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. A trait-object adapter registry now | dynamic dispatch per file; negligible | generality before a second adapter exists | — | ADR 0710: the contract must be proved on two libraries first |
| B. Concrete modules per rule set behind one `Adapters` switch, small shared syntax readers, one query surface (`FrameworkFacts`) | static; nothing runs for inactive sets | readable, each rule set testable from source text | — | FW-01 has to extract the trait (planned) |
| C. Rules as data (a pattern language over the tree) | an interpreter | the most declarative | — | too early; Phoenix's `scope`/`resources` semantics are not pattern-shaped |

## Decision
B.

- `Adapters { phoenix, live_view, ecto, ecto_sql }` comes from `mix.lock` entries
  (`"phoenix":` …), or the `mix.exs` deps before the first `deps.get`. Each flag turns on
  its rules and its UI. The Migrations tab and its commands need `ecto_sql`.
- Rules live in `framework/{router,module,ecto,verified,heex}.rs`. They are written over
  the small readers in `syntax.rs`: call name, arguments, `do` block, keyword list,
  literals, alias expansion, and the anonymous-call form `attr.(…)` (ADR 0894).
- One query surface: routes, the component a tag calls, the route a `~p` means, the uses
  of a route path, schemas, the migrations that touch a table, and HEEx checks.
- `FrameworkFacts::from_sources` builds from in-memory text, so every rule is tested
  without a project on disk.

## Consequences
- FW-01 can lift `Adapters` into a per-package list and the rule modules behind a trait
  once Oban or Absinthe gives a second shape. Nothing here is public API.
- No plugin system and no user rules (ADR 0710's FW-04 comes later).
