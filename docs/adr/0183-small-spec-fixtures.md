# 0183 — The missing §11.1 fixtures: DB-free Phoenix app, generated path/platform tree, distributed, package and fault inputs

**Status:** accepted (lead agent reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-03 (fixture half), under spec §13.0 · **Tickets:** A-03

## Context
Spec §11.1 lists nine fixtures; `library`, `parse`, `otp` and `umbrella` existed. Missing:
Phoenix (3), path/platform (6), distributed dev (7), package fixtures (8), fault fixtures
(9). Part of items 6–9 are behaviours (process kill, external changes, network failure,
helper crash, cancellation) that only the owning crates' tests can create.

## Alternatives and decision, per fixture

| Fixture | Options considered | Chosen, and why (1 perf · 2 devx · 3 UI) |
|---|---|---|
| `phoenix` | (a) `mix phx.new` output with Postgres; (b) hand-written app with an `Agent`-backed context and `embedded_schema`; (c) only point at hexpm | (b): runs and tests (9 pass) without a database, which is the spec's "DB-free subset for smoke tests" (2); still has router, controller, context, schema, HEEx, `attr`/`slot` components, LiveView with streams, verified routes, formatter plugin, esbuild/tailwind watchers (3). `mix.lock` committed, deps not (≈ 30 MB). hexpm covers scale (1). |
| `path-platform` | (a) commit the tree; (b) generate it per OS in xtask | (b): git can't carry symlinks to Windows without privileges, nor case-only twins to case-insensitive file systems, and NFC/NFD names change on macOS checkouts; generating per OS gives each machine its real behaviour and records what it couldn't create (2). The Linux tree is pinned by digest. |
| `distributed` | (a) scripts with a committed cookie; (b) scripts with a random per-checkout cookie | (b): no secret-looking value in the repo (hard rule); `Dist.Peers` records visible/hidden `nodeup`/`nodedown` and never reconnects by itself, so "observation creates no new connections" is testable (2). Smoke-tested: a hidden peer is recorded as `:hidden`. |
| `packages` | (a) one `mix.exs` per shape; (b) a recorded Hex fixture server now | (a): the edit planner (C-12) needs the shapes; recorded metadata and a fixture server belong to C-11/C-13 and would be guesses today (2). |
| `faults` | (a) only files that are inputs (LSP frames, broken projects, huge output, out-of-window toolchain); (b) also simulate crashes/delays here | (a): crashes, delays, cancellation and hash mismatches are made by the tests themselves; files here are exact byte inputs (frames are computed, not typed) (2). |

All Elixir files under `fixtures/` still pass ide-index's whole-directory tests
(`scan_diff`, `workspace_merge`, `alloc`), so they don't disturb existing goldens.

## Consequences
- `fixtures/manifest.toml` lists all of them; the README in each directory says what each
  file exercises.
- `fixtures/phoenix` needs network once (`mix deps.get`) for anyone compiling it.

## How to overrule
Replace `fixtures/phoenix` with `mix phx.new` output (and a database in CI), or commit the
path/platform tree and skip it on OSes that can't check it out.
