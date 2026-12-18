# 0020 — Rust toolchain pin: 1.100.1

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-01, A-04

## Context
A-01 pinned Rust 1.98.1 (the installed stable). gpui 0.3.0's macros use `str::trim_prefix`,
stable only from Rust 1.100: on 1.98.1 the build fails with `E0658 trim_prefix_suffix`
(`gpui-macros-0.3.0/src/derive_inspector_reflection.rs:169`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Pin 1.100.1 | Same or better codegen | One toolchain for all crates; current stable | — | None found |
| B. Stay on 1.98.1, use an older gpui | — | Older gpui-component, diverging from gpui-kit's tested set | Older components | Older platform backends |
| C. Nightly | — | Unstable toolchain in CI | — | Breakage |

## Decision
Option A: `rust-toolchain.toml`, workspace `rust-version`, `ci.yml` and `demo.yml` move to 1.100.1.

## Reasoning
It's the minimum version for the chosen frontend (ADR 0003) and a stable release; the
alternatives cost developer experience for nothing.

## How to overrule
Revert the four pins; ADR 0003's frontend must then change too.
