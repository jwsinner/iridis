# 0841 — `lint_demo` fixture and gated tests; manifest entry proposed (protected file)

**Status:** accepted. Lead note (2026-12-23, C-22 merge): the manifest entry was applied in the manifest's schema (spec, description, budgets, produced_by in place of purpose and deps).
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0830, 0833, 0834

## Context
Acceptance: on a fixture with one Credo issue and one Dialyzer warning, both show in
Problems at the right places; fixing the Credo issue and saving clears it; nothing runs in
an untrusted folder. Tests must not contact hex.pm. `fixtures/manifest.toml` is lead-only.

## Decision
- **`crates/ide-mix/tests/data/lint_demo`** is a small Mix project:
  - `credo ~> 1.7` and `dialyxir ~> 1.4`, both `only: [:dev, :test], runtime: false`;
  - `.credo.exs` with `strict: false`;
  - PLTs under `priv/plts` (git-ignored);
  - a `mix.lock` resolved offline from the local Hex cache: bunt 1.0.0, credo 1.7.19,
    dialyxir 1.4.9, erlex 0.2.9, file_system 1.1.1, jason 1.4.5.
- **The two findings:**
  - `lib/lint_demo.ex:14:8`: `|> IO.inspect()`, which Credo reports as
    `Credo.Check.Warning.IoInspect`;
  - `lib/lint_demo/prices.ex:11`: `@spec with_tax(non_neg_integer()) :: atom()` on a
    function returning an integer, which Dialyzer reports as `invalid_contract`.
- **`crates/ide-mix/tests/lint.rs`:** gated by `IRIDIS_ELIXIR_TESTS=1` and `--ignored`. It
  copies the fixture to a scratch directory and runs `deps.get` with `HEX_OFFLINE=1`
  through the queue. Four tests:
  - Credo issue at the right place, then fixed, saved and cleared;
  - the explanation comes from the installed check docs;
  - Dialyzer warning at the right place, PLT progress, and a cached second run;
  - untrusted runs nothing, and a cancelled run stops.

## Proposed `fixtures/manifest.toml` entry (for the lead)

```toml
[[fixture]]
name = "lint-demo"
kind = "committed"
path = "crates/ide-mix/tests/data/lint_demo"
licence = "LicenseRef-Proprietary (Iridis)"
purpose = "C-22: one Credo issue (Warning.IoInspect) and one Dialyzer warning (invalid_contract)"
deps = "credo 1.7.19, dialyxir 1.4.9 (+ bunt, erlex, file_system, jason) from the local Hex cache, HEX_OFFLINE=1"
```
