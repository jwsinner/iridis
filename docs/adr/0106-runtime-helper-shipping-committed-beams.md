# 0106 — Shipping the runtime helper: OTP 27 beams committed, embedded in the IDE, installed to a content-addressed cache

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-12, under spec §13.0 (lead agent reviews) · **Tickets:** A-12

## Context
Spec §8.8.1: the helper is Erlang, compiled with the oldest OTP in the window, with no
Elixir dependency, so one build serves every cell. The supported window (ADR 0050) is
Elixir 1.19/1.20 on OTP 27–29; the oldest OTP is 27. The IDE build (Rust, including the
Windows demo build) must not need an Erlang installation.

## Research
- Beams compiled by OTP N load on N+1 and N+2 (OTP's compatibility policy); verified: the
  OTP 27 beams pass all 13 `helper_elixir` tests on OTP 27, 28 and 29 (4 cells).
- `erlc +deterministic` output is byte-identical across runs and machines for the same OTP
  release (no paths or timestamps in the beam); `cargo xtask helper --check` recompiles
  and compares. Three beams, 27 KiB together.
- A-11 compiles its formatter on first use with the project's `elixirc` (ADR 0092) because
  Elixir beams depend on the Elixir minor; the helper has no such dependency, so it can be
  built once.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Beams committed in `helper/ebin` (OTP 27 `erlc +deterministic +warnings_as_errors`), `include_bytes!` into `ide-runtime`, written once to `<cache>/runtime-helper-<vsn>-<fnv64>/ebin` (temp dir + stamp + rename); CI checks beams match sources on the OTP 27 cell** | No compile at attach; install is a few `stat` calls after the first time | Rust builds need no Erlang; one artifact for every cell; a forgotten rebuild fails CI | Attach is instant on first use | Committed binaries in the repository (small, reproducible, checked) |
| Compile on first use with the project's `erlc` | ~0.3 s first attach per toolchain | Same as A-11's approach, but unnecessary for plain Erlang | First attach waits | Newer OTP's beams would not load on an older VM if the toolchain changes |
| `cargo` build script running `erlc` | — | Every Rust build needs OTP 27 installed (Windows demo machines too) | — | — |

## Decision
As in the bold row. `HelperDist::install(default_cache_dir())` returns the `ebin` to pass
to `instrument`; `HelperDist::from_ebin` uses a given directory (development). The install
directory name contains the helper version and a hash of the embedded beams, so different
IDE versions never share a directory and an install is never modified in place. `cargo
xtask helper` rebuilds `helper/ebin` (refuses a non-27 `erlc`); `cargo xtask helper
--check` runs in the CI `runtime (elixir-1.19/otp-27)` job.

## Reasoning
Performance: nothing to compile at attach. Developer experience: the Rust build stays
Erlang-free; the check makes the committed beams trustworthy.

## Consequences
When the window drops OTP 27, rebuild with the new oldest OTP (`ERLC=… cargo xtask helper`)
and update the check's release. Old cache directories are left in place (a later ticket can
prune them with the ExUnit formatter cache).

## How to overrule
Switch `BEAMS` to compile-on-first-use as in ADR 0092; the injection and protocol stay.
