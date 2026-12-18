# 0184 — CI fetches the pinned fixtures (proposed text for protected workflow files)

**Status:** accepted (lead agent applied the workflow text, 2026-12-18; scanner step is continue-on-error until the `not in?` fix)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-03 (fixture half), under spec §13.0 · **Tickets:** A-03

## Context
ADRs 0180–0182 add `cargo xtask fixtures` and pin `phoenix-with-deps` and
`umbrella-with-deps`. Nothing in CI fetches them yet, so:
- a broken pin (a deleted upstream commit, a Hex package retired and removed, a moved git
  dep ref) would only show up on someone's machine;
- the nightly reference run can't measure `fs.walk`, `index.cold`, `search.quickopen`,
  `search.project` or `mem.idle` on the fixture `perf/budgets.toml` names.

`perf/budgets.toml` needs **no change**: every `fixture =` value there is in
`fixtures/manifest.toml`, and a test (`every_budget_fixture_is_in_the_manifest`) keeps it
that way.

## Research
- A cold fetch of both projects takes ≈ 30 s on the dev machine and downloads ≈ 55 MB
  (git packs 19 MB, Hex tarballs 24 MB, git deps). The cache is 224 MB unpacked.
- `Swatinem/rust-cache` caches `target/` but prunes what isn't a build artifact, so it
  can't be relied on for `target/fixtures`; `actions/cache` with an explicit path can.
- A key on `hashFiles('fixtures/manifest.toml', 'fixtures/support/elixir_gen.rs')` changes
  exactly when a pin or the generator changes. A restored cache is re-verified offline by
  `fetch` (≈ 0.3 s), so a stale or tampered cache is refetched, not used.
- Hosted runners need Elixir/OTP: `erlef/setup-beam` with 1.20.5 / 29.2 (the pins in the
  manifest); on the self-hosted runner `~/.local/iridis-toolchains` is used.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. A path-filtered `fixtures` job in ci.yml + a fetch step in perf-nightly.yml** | Nightly numbers on the budget fixtures | Pin breakage shows in the PR that changes a pin, and nightly for upstream changes | — |
| B. Fetch in every CI job | Same | +30 s and network on every job; flaky on GitHub/Hex outages | — |
| C. Leave CI alone | Budgets stay measured on synthetic trees | Breakage found late | — |

## Decision (proposed)
Option A.

**`.github/workflows/ci.yml`:** in the `changes` job, add a `fixtures` output with the
filter `'^(fixtures/|xtask/src/fixtures\.rs|\.github/workflows/ci\.yml)'`, emitted `true`
on the weekly schedule. Then add this job:

```yaml
  # Pinned fixtures (ADRs 0180-0184): fetch, verify, and the scans that need them.
  fixtures:
    needs: changes
    if: needs.changes.outputs.fixtures == 'true'
    runs-on: ubuntu-24.04
    timeout-minutes: 20
    steps:
      - uses: actions/checkout@v4
      - uses: erlef/setup-beam@v1
        with:
          otp-version: "29.2"
          elixir-version: "1.20.5"
          version-type: strict
      - uses: dtolnay/rust-toolchain@master
        with:
          toolchain: "1.100.1"
      - uses: Swatinem/rust-cache@v2
      - uses: actions/cache@v4
        with:
          path: target/fixtures
          key: fixtures-${{ hashFiles('fixtures/manifest.toml', 'fixtures/support/elixir_gen.rs') }}
      - name: Fetch and verify
        run: cargo xtask fixtures fetch && cargo xtask fixtures verify
      - name: Dependency licences (copyleft is flagged for review)
        run: cargo xtask fixtures licences
      - name: Scanner agrees with tree-sitter on the fixtures
        run: |
          IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
            cargo test --release -p ide-index --test scan_diff -- --ignored --nocapture
```

The last step fails today on one file (`phoenix_pubsub/lib/phoenix/tracker/state.ex`,
`not in?(…)`; docs/perf/a-03-fixtures.md, "Findings"). Add it once ide-index fixes that,
or mark it `continue-on-error: true` until then.

**`.github/workflows/perf-nightly.yml`:** before "Fix CPU frequency":

```yaml
      - uses: actions/cache@v4
        with:
          path: target/fixtures
          key: fixtures-${{ hashFiles('fixtures/manifest.toml', 'fixtures/support/elixir_gen.rs') }}
      - name: Fetch the pinned fixtures
        run: cargo xtask fixtures fetch
```

**Later, not now:** fixture-backed instruction-count benches (e.g. an `index_cold` and a
`walk` bench over `phoenix-with-deps`) once every machine that runs the gate fetches the
fixtures. Adding them before then would make `cargo xtask perf` results depend on whether
the fixtures happen to be present.

## Reasoning
1. **Performance.** The nightly run measures the budgets on the fixtures they name.
2. **Developer experience.** Pin breakage is caught where it's caused, at ≈ 30 s cold and
   ≈ 1 s warm, and only on PRs that touch fixtures.
3. **UI polish.** —

## Consequences
- The CI cache holds ≈ 225 MB per manifest version.
- Hosted runners depend on GitHub and repo.hex.pm being up for that job.

## How to overrule
Don't apply it (option C), or fetch in every job (option B).
