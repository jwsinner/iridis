# 0233 — Default requirement and release: hex.pm's snippet rule (from hexpm's source), newest non-retired stable release, requirements parsed and matched as Elixir does

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-11/C-12, under spec §13.0 (lead agent reviews) · **Tickets:** C-11 (acceptance: "default requirement verified against the hex.pm configuration snippet for ≥ 1.0 and 0.x packages"), C-12

## Context
W12 step 5: the default requirement matches the hex.pm configuration snippet:
`~> MAJOR.MINOR` for ≥ 1.0, `~> 0.MINOR.PATCH` for 0.x; exact and manual requirements are
available; pre-releases excluded unless requested; the proposal is not a resolution
guarantee. A manual requirement must be valid before it is written into `mix.exs`.

## Research
- hexpm (Apache-2.0), `lib/hexpm_web/views/package_view.ex` at fixture commit `3403e0a`:
  `snippet_version(:mix, %Version{major: 0, …, pre: []})` → `"~> 0.#{minor}.#{patch}"`;
  `pre: []` → `"~> #{major}.#{minor}"`; otherwise `"~> #{major}.#{minor}.#{patch}-#{pre}"`.
  `dep_snippet(:mix, …)` → `{:name, "req"}`, or `{:app, "req", hex: :name}` when the
  release's `meta.app` differs. The package endpoint's snippet uses the latest stable
  release, else the latest; retired releases are not skipped.
- Elixir's `Version` (Apache-2.0), probed on 1.20.5: full versions only (`1.0` and leading
  zeros rejected); requirements allow `MAJOR.MINOR` only after `~>`; operators `~> == != >
  >= < <=` or a bare version; `and`/`or`. `match?(v, r, allow_pre: false)` (the resolver's
  rule): a pre-release satisfies `>`, `>=`, `~>` only when that clause's operand is itself a
  pre-release; `<`, `<=`, `==`, `!=` don't restrict.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Re-implement the snippet rule and the requirement grammar in Rust; verify against hex.pm's `configs["mix.exs"]` and against Elixir** | Microseconds, offline | Unit tests plus recorded and live comparisons | Works untrusted and offline (installed deps) | Drift if hex.pm changes its rule (live test catches it) |
| B. Use hex.pm's `configs["mix.exs"]` string as is | No code | Must parse it back to change scope options | Only for the latest stable; not for other releases or offline | Inserting server text into `mix.exs` |
| C. Ask Elixir/Hex (`Version.parse_requirement`) | VM boot per check | Needs trust | Not untrusted | — |

## Decision
Option A.

- `version::default_requirement(&Version)` exactly as hexpm's `snippet_version(:mix, …)`;
  `exact_requirement` = `== x.y.z`; `Requirement::parse` / `matches` as described above
  (`matches` uses `allow_pre: false`).
- `Package::default_release(include_pre)`: the highest version (SemVer order) that is not
  retired, stable unless `include_pre`; `None` if all candidates are retired (the UI asks).
  This deliberately differs from hex.pm's snippet, which may point at a retired release.
- `dep_tuple` adds `hex: :package` when the chosen release's `meta.app` differs.

## Verification (C-11 acceptance)
- Recorded responses (2026-12-18), `tests/default_requirement.rs`: jason 1.4.5 `~> 1.4`, plug
  1.20.6 `~> 1.20`, phoenix 1.8.19 `~> 1.8`, mint 1.12.1 `~> 1.12`, telemetry 1.4.3 `~> 1.4`;
  0.x: ex_doc 0.40.5 `~> 0.40.5`, req 0.7.5 `~> 0.7.5`; app ≠ package: eini_beam 2.2.5
  `{:eini, "~> 2.2", hex: :eini_beam}`. Our tuple equals hex.pm's release snippet and the
  package snippet in every case.
- Live (`-- --ignored`), same day: the same plus ecto 3.15.0 `~> 3.15`, nimble_options
  1.2.0 `~> 1.2`, credo 1.7.19 `~> 1.7`; all equal.
- jason's newest version is 1.5.0-alpha.2: the default release is 1.4.5; with pre-releases
  requested, `~> 1.5.0-alpha.2` (hexpm's form).
- Elixir 1.20.5 cross-check (`tests/elixir.rs`, gated): 26 requirement strings parse/fail
  identically; 20 version/requirement pairs match identically.

## Reasoning
1. Performance: no request or process to propose a requirement. 2. Developer experience:
   the rule is ten lines with a named, licensed source and tests against both upstreams. 3.
   UI polish: the requirement appears with the release picker immediately, also for
   installed packages offline; a typo in a manual requirement is caught before the file is
   touched.

## How to overrule
Change `default_requirement` / `Package::default_release` in `crates/ide-hex/src/version.rs`
and `api/types.rs`; the recorded test pins today's hex.pm output.
