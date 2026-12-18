# 0050 — Toolchain window, Expert pin, Mix lock and JSON findings

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-08, under spec §13.0 (lead agent reviews) · **Tickets:** A-08 (used by A-09, C-02, C-05, every ticket that names "every cell")

## Context
Spec §2.4 defines the window as Elixir minors N (latest stable) and N−1, each with the two
newest OTP majors that Elixir release officially supports, the Hex version Mix installs for
them, and one pinned Expert release (§8.3) that supports every cell; if no Expert release
covers the window, the window shrinks. A-08 must write the concrete cells and the Expert pin
into `capabilities/matrix.toml`, decide whether the supported Mix versions lock concurrent
compilation (MX-05) and confirm standard-library JSON for the project probe (§8.4).

## Research
All checked on 2026-12-18.

- **Latest Elixir.** `https://builds.hex.pm/builds/elixir/builds.txt`: newest stable is
  v1.20.5 (2026-10-29); v1.21.0-rc.0 (2026-11-30) is a release candidate; newest 1.19 is
  v1.19.7 (2026-10-29). So N = 1.20, N−1 = 1.19.
- **Compatibility table** (`hexdocs.pm/elixir/compatibility-and-deprecations.html`): 1.20
  supports OTP 27–29, 1.19 supports OTP 26–28. hex.pm builds agree: 1.20.x is built for
  OTP 27/28/29, 1.19.x for 26/27/28 (no 1.19 build for OTP 29). Two newest each: 1.20 → 29, 28;
  1.19 → 28, 27.
- **Newest OTP patches** (`builds.hex.pm/builds/otp/amd64/ubuntu-24.04/builds.txt`):
  29.2, 28.5.0.10, 27.3.4.21 (all 2026-12-09).
- **Hex** (`builds.hex.pm/installs/hex-1.x.csv`): `mix local.hex` installs Hex 2.8.0 for every
  Elixir ≥ 1.16, so 2.8.0 for all four cells.
- **Expert** (`gh api repos/expert-lsp/expert/releases`): stable releases v0.1.0 (2026-03-30)
  to v0.2.6 (2026-12-08); a rolling `nightly`. Each release has one self-contained Burrito
  binary per platform (linux amd64/arm64, darwin amd64/arm64, windows amd64) and
  `expert_checksums.txt` (SHA-256; identical to GitHub's asset digests, checked). No Windows
  arm64 build.
  - v0.2.6 `pages/installation.md`: "Expert aims to support Elixir versions 1.15.3 with
    Erlang 25.0 and later"; OTP 27 caveat: "dramatically more memory due to a bug in Erlang's
    ETS table compression".
  - v0.2.6 `pages/architecture.md`: Expert builds and runs its engine **with the project's
    Elixir and OTP** (`build_engine.exs` run by the project's `elixir`), so the cell's
    toolchain, not Expert's bundled one, is what must be compatible.
  - v0.2.6 `.github/matrix.json` (its CI): engine/forge/expert tested on 1.20/OTP 29 (Linux
    and Windows), 1.19/OTP 28, and 1.18, 1.17, 1.16 cells. 1.20/OTP 28 and 1.19/OTP 27 are
    not in Expert's CI but are inside the claimed range.
- **Mix build lock.** Source: `Mix.Project.with_build_lock/2` wraps `compile.all`,
  `compile.elixir`, `compile.erlang` and `deps.compile` since v1.18.0 (absent in v1.17.0;
  `lib/mix/lib/mix/sync/lock.ex` added in 1.18). Identical in v1.19.7 and v1.20.5. The
  waiting process prints `Waiting for lock on the build directory (held by process <os pid>)`
  to stderr; `with_deps_lock` prints the same for the deps directory;
  `MIX_OS_CONCURRENCY_LOCK=0|false` disables locking. Lock files live under
  `System.tmp_dir!()/mix_lock_user<uid>/<md5(build path)>`.
  **Experiment** (this machine, hex.pm builds in `~/.local/iridis-toolchains`): a project
  whose module body sleeps 3 s; `mix compile` started, a second `mix compile` started 0.7 s
  later. Every cell: both exit 0, wall ≈ 3.4 s (not 6.4 s), the second prints the waiting
  message and compiles nothing. Elixir 1.18.4/OTP 27 (outside the window): the lock works but
  the first run crashed in protocol consolidation (`File.Error` writing
  `consolidated/Elixir.JSON.Encoder.beam`), so 1.18's lock did not cover everything.
- **CI confirmation** (run 50208263769, `ci.yml` dispatched with `jobs=toolchain`): the five
  Linux `toolchain` jobs (four cells installed by erlef/setup-beam with exact versions, plus
  1.18.4/27.3.4.21) and the Windows job (1.20.5/OTP 29.2) passed. The doctor reported exactly
  the pinned versions, the untrusted (files-only) answer matched the runtime one, the
  out-of-window toolchain was reported with "Elixir 1.18 is older than the supported window",
  and the second concurrent `mix compile` printed the lock message on Linux and on Windows.
- **JSON.** `JSON` was added in Elixir 1.18. `elixir -e 'JSON.encode!(%{a: [1, "x", nil, 1.5]})'`
  printed `{"a":[1,"x",null,1.5]}` on all four cells (and on 1.18.4). The toolchain probe
  also reports `Code.ensure_loaded?(JSON)` per resolved toolchain.

## Alternatives

### D1. The window

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Spec rule literally: 1.20 × {29, 28}, 1.19 × {28, 27} (4 cells)** | Mix lock and JSON present in all cells: MX-05 can rely on "waiting for Mix"; probe needs no JSON fallback | Covers most current projects (1.19 is three months behind 1.20 in adoption) | — | 1.19/OTP 27 carries Expert's ETS memory caveat |
| B. Include 1.21.0-rc.0 as N | — | Early adopters covered | — | A release candidate changes under us; spec says "latest stable" |
| C. Shrink to the two cells Expert's CI runs (1.20/29, 1.19/28) | Fewer CI jobs | Rejects common OTP 28 + 1.20 and OTP 27 + 1.19 setups | — | Contradicts the spec rule without a coverage gap to justify it |
| D. Add 1.19 × 26 (all supported OTPs) | — | Wider | — | More cells to test in every ticket; spec says two newest |

### D2. Expert pin

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. v0.2.6 (latest stable, 2026-12-08)** | Includes v0.2.5's completion performance work | Newest fixes (HEEx in `~H`, hover without beams) | — | Ten days old |
| B. v0.2.4 (oldest of the current minor still recent) | Lacks v0.2.5 completion speedup | Older bugs | — | Longer soak |
| C. `nightly` | — | — | — | Not a release; not pinnable by version |

### D3. Matrix layout

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Cells are toolchain cells (`elixir-1.20/otp-29`); platforms listed once** | — | 4 readable columns; OS differences go in the cell value or a note | Readable matrix.md | An OS-specific gap must be spelled out in text |
| B. Cells include the OS (`linux-x86_64/elixir-1.19/otp-28`, as the old placeholder showed) | — | 20 columns; most rows identical across OSes | Unreadable table | — |

### D4. Where the runtime reads the window

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Rust constants in `ide-mix::window` mirrored from matrix.toml; a unit test fails on drift** | Zero runtime cost | One place to edit plus a failing test that points at the other | — | — |
| B. `include_str!` matrix.toml and parse at startup | TOML parse at first use (~100 µs) | Single source | — | Runtime dependency on a docs file's format |

## Decision
D1 A: cells `elixir-1.20/otp-29`, `elixir-1.20/otp-28`, `elixir-1.19/otp-28`,
`elixir-1.19/otp-27`; any patch of the minor, any release of the OTP major; pre-releases are
outside. CI tests 1.20.5/29.2, 1.20.5/28.5.0.10, 1.19.7/28.5.0.10, 1.19.7/27.3.4.21, plus
1.18.4/27.3.4.21 as the out-of-window check. Hex 2.8.0.
D2 A: Expert v0.2.6, per-platform SHA-256 in `capabilities/matrix.toml` `[expert.assets]` and
`ide_mix::window::EXPERT`.
D3 A. D4 A.
Mix-lock row: `supported` in every cell (Mix locks; contention with a CLI run shows as
"waiting for Mix"). JSON row (new, required): `supported` in every cell.

## Reasoning
Performance: every cell has Mix's build lock and the JSON module, so C-05 can detect contention
from Mix's own message instead of guessing, and the project probe has a single code path.
Constants instead of runtime parsing cost nothing at startup. Developer experience: the spec's
rule gives four cells that match what Elixir itself supports newest-first; shrinking would
reject common setups without evidence of an Expert gap (Expert claims ≥ 1.15.3/OTP 25 and
builds its engine with the project's toolchain). The latest stable Expert carries the latest
fixes and a completion speedup. The accepted risk is that two cells are not in Expert's own CI;
A-09's per-cell integration tests are the check, and a failure there shrinks the window by a
superseding record (spec §2.4).

## Consequences
- `capabilities/matrix.toml` now has `cells`, `platforms`, `[window]` (tested versions, Hex,
  out-of-window toolchain) and `[expert]`; `cargo xtask matrix` renders them.
- CI `toolchain` jobs (Linux, one per cell plus `outside`) and `toolchain-windows`
  (1.20/OTP 29) run `crates/ide-mix/tests/cells.rs`, which reads the expected versions from
  matrix.toml and exercises the Mix lock.
- A-09 downloads `EXPERT.download_base + asset.file` and verifies `asset.sha256`; it must
  record the OTP 27 memory caveat as a known limitation if it reproduces.
- C-05: treat `Waiting for lock on the build directory` on stderr as "waiting for Mix"; a user
  with `MIX_OS_CONCURRENCY_LOCK=0` gets the warning path.
- Changing the window: edit matrix.toml (`cells`, `[window.tested]`), `ide-mix/src/window.rs`
  (`WINDOW`) and the `toolchain` CI matrix, with a superseding record.

## How to overrule
Edit the three places above. Dropping a cell removes a CI job; adding 1.19/OTP 26 or a 1.21 cell
needs hex.pm builds for it (1.19 has OTP 26 builds; 1.21 only release candidates today).

## Revisions
