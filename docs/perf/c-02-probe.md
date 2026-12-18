# C-02 — Project probe time (`probe.time`) and provisional detection

Ticket C-02 · Budgets: `probe.time` is new and **measured, not budgeted** (tickets §3.2:
toolchain time is tracked, not gated); `ttw.s2` (provisional view) is the gated budget it
feeds · Crate: `ide-mix` · Decisions: ADRs 0132–0134

**Machine (Tier 0, informational per tickets §3.5):** Intel i7-11850H, 8 cores / 16
threads, 32 GiB RAM, NVMe; Ubuntu, Linux 6.8; rustc 1.100.1, release build. Shared with
other agents' builds (load average 2–4 during the runs); governor not pinned, so numbers
carry roughly ±10% noise.

Reproduce (one cell first on `PATH`):

```text
IRIDIS_CELL=elixir-1.20/otp-29 cargo test --release -p ide-mix --test probe -- --nocapture --test-threads=1
cargo test --release -p ide-mix --lib parse_is_fast -- --nocapture
```

## What is measured

`probe.time` = wall time of `ide_mix::project::probe::run`: install check, spawn of the
project's `elixir` through `ide-proc` (via the `TrustedProject` token), VM boot, Mix start,
`mix.exs` evaluation (and each umbrella child's), JSON written to the cache, exit, read
and parse. **First run** per toolchain also compiles the probe module and saves its beam
(ADR 0133); **warm** runs load the cached beam. Five warm runs per fixture after the first.

## Results per cell

| Cell | Library (dev) first run | Library warm min / median / max | Umbrella (test) first run | Umbrella warm min / median / max |
|---|---|---|---|---|
| elixir-1.20/otp-29 (1.20.5 / 29.2) | 350 ms | 292 / 293 / 294 ms | 348 ms | 293 / 298 / 299 ms |
| elixir-1.20/otp-28 (1.20.5 / 28.5.0.10) | 363 ms | 295 / 300 / 311 ms | 375 ms | 306 / 308 / 312 ms |
| elixir-1.19/otp-28 (1.19.7 / 28.5.0.10) | 356 ms | 296 / 300 / 302 ms | 364 ms | 304 / 309 / 311 ms |
| elixir-1.19/otp-27 (1.19.7 / 27.3.4.21) | 360 ms | 298 / 299 / 303 ms | 368 ms | 303 / 308 / 318 ms |

The umbrella costs ≈ 8 ms more than the single app (two more `mix.exs` evaluated).

## Where the time goes (floor analysis)

Shell measurements on the same machine, best of 5–7 (elixir-1.20/otp-29, library):

| Step | Time |
|---|---|
| `elixir -e ''` (VM boot, Elixir start) | 147 ms |
| `+ Application.ensure_all_started(:mix)` + `Mix.Project.in_project` (compiles `mix.exs`; the compiler's first use ≈ 110 ms) | 273 ms |
| probe via cached beam, from the shell | 281 ms |
| probe via cached beam, through `ide-mix` (`probe.time`) | 292 ms |
| probe compiled from source every run (rejected alternative) | 324 ms |

Floor for this design: VM boot + Mix + compiling `mix.exs` ≈ 273 ms; the probe's own
work (describing the project, JSON) ≈ 8 ms; IDE overhead (spawn through `ide-proc`,
process-group bookkeeping, stop/cleanup, file I/O) ≈ 11 ms. Achieved ÷ floor ≈ 1.07.

Two changes made while measuring:

- **Cached beam instead of a script:** −45 ms per probe (−14%); ADR 0133.
- **`run::capture` waits on stdout EOF** instead of `ide-proc`'s exit polling (which backs
  off to 32 ms): −27 ms per probe and on every short toolchain command (`resolve`'s
  `elixir -e`, `mise env`); ADR 0133.

What is left is the BEAM: a further step down would need a persistent VM (a probe server
kept warm between re-probes), which would hold project code loaded and is not worth its
lifecycle cost for an operation that runs on open and after `mix.exs`/lock/config edits.

## Provisional detection (untrusted, files only)

`files::detect` on the umbrella fixture (three `mix.exs` read and parsed with tree-sitter,
one directory listing): **0.21 ms** (release), 0.32 ms (debug). It runs on every open
before anything else and never spawns, so the provisional Application view is available
within `ttw.s2` regardless of trust.
