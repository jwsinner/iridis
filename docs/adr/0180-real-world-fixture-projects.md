# 0180 — Real-world fixtures: hexpm as `phoenix-with-deps`, elixir-ls as `umbrella-with-deps`

**Status:** accepted (lead agent reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-03 (fixture half), under spec §13.0 · **Tickets:** A-03

## Context
A-03 asks for "two large real-world open-source Elixir projects (license-reviewed) for
scale: one Phoenix application and one umbrella, each with dependencies fetched".
`perf/budgets.toml` measures `index.cold`, `fs.walk`, `search.quickopen`, `search.project`
and `mem.idle` on `phoenix-with-deps`; until now those ran on synthetic trees or a scratch
corpus (Phoenix + LiveView + Ecto release tarballs). The projects are downloaded for local
testing, never committed or shipped, but they still have to be permissively licensed
(tickets §2, T8), and `mix deps.get` must work from their lock file.

## Research
Measured with the GitHub API and trial fetches on 2026-12-18 (`.ex`/`.exs` counts exclude
`deps/`):

**Phoenix application**

| Candidate | Licence | Elixir source | Deps (lock) | Phoenix / LV | Realism vs spec §11.1 item 3 | Activity |
|---|---|---|---|---|---|---|
| **hexpm/hexpm** | Apache-2.0 | 1,110 files + 75 HEEx, 7.6 MB | 159 (156 fetched), 3 git, pinned by ref | 1.8.17 / 1.2.15, Ecto, Oban | Router, controllers, contexts, schemas, HEEx, LiveView, tests, `Phoenix.LiveView.HTMLFormatter` plugin, esbuild + tailwind watchers; requires Elixir ~> 1.20 (our dev cell) | pushed 2026-12-17; the Elixir core team's app |
| nerves-hub/nerves_hub_web | Apache-2.0 | 1,536 files + 68 HEEx, 12.4 MB | 150, 2 git (one a sparse checkout of the lucide icon repo, one a fork *branch*) | 1.8.19 / 1.2.16 | Strong LiveView app; no dev watchers | active |
| supabase/realtime | Apache-2.0 | 731 files, 6.0 MB | 117, 3 git | 1.8.18 / 1.2.18 | Channels-heavy, 7 HEEx files | active |
| livebook-dev/livebook | Apache-2.0 | 443 files, 3.4 MB | 72, 1 git | 1.8.17 / 1.2.15 | No Ecto/database, few HEEx files | active |
| asciinema/asciinema-server | Apache-2.0 | 431 files + 89 HEEx, 1.4 MB | 90, 0 git | 1.8.16 / 1.2.13 | Good, smaller | active |
| thechangelog/changelog.com | not detected (NOASSERTION) | 599 files, 1.4 MB | 108, 3 git | 1.8.3 | Good | active |
| plausible/analytics, teslamate | AGPL-3.0 | — | — | — | rejected (licence) | — |

**Umbrella**

| Candidate | Licence | Apps | Elixir source | Deps | `mix deps.get` | Notes |
|---|---|---|---|---|---|---|
| **elixir-lsp/elixir-ls** | Apache-2.0 | 3 (`language_server`, `debug_adapter`, `elixir_ls_utils`) | 1,014 files, 3.7 MB (incl. deliberately broken test fixtures) | 16 (8 git forks pinned by ref) | works, 7 s | Elixir ≥ 1.16 (in our window), 8 formatter configs, 87 test files; pushed 2026-12-12 |
| UrbanOS-Public/smartcitiesdata | Apache-2.0 | 36 | 1,261 files, 4.2 MB | 171 | **fails at HEAD**: `Registry dependencies mismatch against lock (divo_kafka 0.1.6)` (the lock was edited by hand) | Phoenix 1.5, Elixir 1.10 |
| firezone/firezone `elixir/` @ 919d18e (last umbrella commit, Dec 2025) | **Elastic License 2.0** | 3 | 791 files, 3.0 MB | 117 | — | rejected (licence); collapsed to one app since |
| allen-garvey/phoenix-umbrella | MIT | 12 Phoenix apps | 719 files, 0.9 MB | 36, 0 git | works | single maintainer, webpack, small |
| blockscout/blockscout | GPL-3.0 | 4 | — | — | — | rejected (licence) |
| mreishus/demon_spirit_umbrella, grrrisu/thundermoon-umbrella | MIT | 2–4 | ≈ 0.2 MB | ≈ 50 | — | too small |

Trial fetch results with the pinned toolchain (Elixir 1.20.5 / OTP 29.2, Hex 2.8.0): hexpm
fetched 156 packages (79 MB) in 6 s; elixir-ls 16 (25 MB without git metadata) in 7 s.
Two independent cold fetches (empty Hex cache) gave byte-identical `deps/` trees, so the
`deps/` digest can be pinned (ADR 0181).

Deps' licences (`cargo xtask fixtures licences`): hexpm — MIT 104, Apache-2.0 48, BSD 1,
ISC 1, `BSD-3-Clause OR ISC OR BSD-4-Clause` 1 (bcrypt_elixir), MPL-2.0 1 (open_api_spex);
no GPL family. elixir-ls — MIT 7, Apache-2.0 7, BSD 1, and `toxic2` (a git dependency by an
elixir-ls maintainer, pulled in through elixir_sense) declares no licence.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. hexpm + elixir-ls** | hexpm is the largest realistic Phoenix app that fetches cleanly: 20 MB of indexable Elixir with deps, 2,868 sources, 37k symbols — 3.6× the old stand-in corpus; elixir-ls adds an umbrella with git deps and hostile test fixtures | Both fetch on the first try with the dev toolchain; hexpm needs Elixir 1.20 (our cell), elixir-ls ≥ 1.16 | hexpm's HEEx/LiveView pages are real material for GUI scenarios later | `toxic2` has no licence (local download only, recorded); hexpm's 3 git deps need github.com |
| B. nerves_hub_web + elixir-ls | Bigger source (12 MB) | A sparse git dep of a large icon repo and a fork *branch* (not a commit) in the lock: slower, less reproducible | Good LiveView | — |
| C. hexpm + phoenix-umbrella | Umbrella only 0.9 MB, 36 deps: little scale | Simplest fetch (hex only) | 12 small Phoenix apps | One maintainer |
| D. hexpm + smartcitiesdata | Largest umbrella | Doesn't fetch at HEAD; an older pin would mean Elixir 1.10-era code that our toolchain window can't compile later | — | — |

## Decision
Option A. `phoenix-with-deps` = hexpm/hexpm @ `3403e0a5860438cc574608fbfcd8c1aa396bc8cf`
(2026-12-17), `umbrella-with-deps` = elixir-lsp/elixir-ls @
`45d989acb01e0cedc8ada2b03cc2b7cd06319f36`, both with deps fetched and not compiled.
Pins, sizes and licence summaries are in `fixtures/manifest.toml`.

## Reasoning
1. **Performance.** The budgets need a corpus shaped like what users open. hexpm is that:
   a production Phoenix 1.8 app with 156 real deps, and big enough that parallel indexing
   and search show their real behaviour (see docs/perf/a-03-fixtures.md). elixir-ls adds
   the umbrella layout, git deps with `.git` directories inside `deps/`, and files with
   syntax errors, which exercises error tolerance at scale.
2. **Developer experience.** Both fetch deterministically with the toolchain we already
   use and need nothing but `git` and `mix`; both are maintained, so later pins stay easy.
3. **UI polish.** hexpm's templates, components and LiveViews give GUI scenarios real
   content (outline, HEEx highlighting) without writing it ourselves.

## Consequences
- The unlicensed `toxic2` git dependency is downloaded into the local cache by
  `mix deps.get`; it is never committed or redistributed. If that is not acceptable, pin
  elixir-ls to a commit before elixir_sense started depending on it.
- open_api_spex (MPL-2.0) and bcrypt_elixir (BSD-4-Clause option) are the only non-MIT/
  Apache/BSD-3/ISC deps; both are local test data only.
- A scanner difference found on hexpm's deps is reported to ide-index (docs/perf/
  a-03-fixtures.md, "Findings").

## How to overrule
Change the fixture's `url`/`commit`/`lock_sha256` in `fixtures/manifest.toml` and re-pin
(`fixtures/README.md`, "Changing a pin"); nerves_hub_web and phoenix-umbrella are the
runners-up.
