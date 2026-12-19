# C-17 Generator preview: performance

Measured 2026-12-19 on the shared Linux machine (i7-11850H, 16 threads, Ubuntu 24.04) under
load from other lanes. Elixir 1.20.5 / OTP 29.2, Phoenix 1.8.19. Decisions are in ADRs
0510–0517. C-17 adds no budget and nothing to the open path (`launch.cold`, `ttw.s1`): the
Generate view is built on first use, and the scratch copy, the run, the capture, the diff,
apply and undo all run on workers.

## Scratch copy (ADR 0510)

A persistent mirror per project under the cache. Sources are copied, `deps/<dep>` and
`_build/dev/lib/<dep>` are symlinked, and only files that changed since the last preview
are copied again. Release build, 20 runs each:

| Fixture | Fresh p50 | Up to date p50 | One file edited p50 |
|---|---|---|---|
| `phoenix` (36 files copied) | 0.89 ms | 0.46 ms | 0.46 ms |
| `phoenix-with-deps` | 37.6 ms | 12.1 ms | 10.7 ms |

These were the alternatives for `phoenix-with-deps`' `deps/`. Copying it costs 95.7 ms fresh. Hard links cost 33.4 ms, but they are unsafe because a dep compiled in the scratch would write through to the project. Symlinks were chosen.

## Generate, capture, apply, undo

Gated real-Mix tests (`IRIDIS_ELIXIR_TESTS=1`), debug build. Here "run" means the generator's
own `mix` run in the scratch copy, which is mostly Mix startup and the generator itself.

| Generator | Run | Capture (stat + byte compare) | Apply | Undo |
|---|---|---|---|---|
| `phx.gen.live Catalog Item items name:string price:decimal` (7 new, 2 edited) | 428 ms | 0.4 ms | 18–20 ms | 5–6 ms |
| `phx.gen.auth Accounts User users --live` (20 new, 6 edited) | 889 ms | 1.1 ms | 55 ms | 13 ms |

The same commands from the GUI (debug build, Xvfb, real Mix, the fixture plus ecto_sql and
`Shop.Repo`):

| Step | `phx.gen.live` | `phx.gen.auth` |
|---|---|---|
| Action → first frame of the Generate view (`generators.open`) | 35–53 ms | 35–53 ms |
| Scratch setup (fresh, 36 files copied) | 2.3 ms | (warm) |
| Run in the scratch copy | 452 ms | 934 ms |
| Capture | 0.6 ms | (included above) |
| Apply | 10 files (routes added) in 21 ms, 1 open tab adopted | 26 files in 54.6 ms, the open `router.ex` adopted and still clean |
| Undo | "3 restored, 7 deleted"; the project is byte-identical to before (`diff -r`) | n/a |

Applying writes the captured bytes and does not re-run the generator, so the diff shown is
exactly what lands on disk (ADR 0512). The gated tests assert this byte for byte.

## Checks

- `cargo xtask perf check-budgets`: see the progress entry (run on this branch).
- No paired launch runs: the startup and keystroke paths are unchanged. The only additions
  outside the Generate view are five actions and palette entries, a "New ▸" submenu in Files,
  one header button in the Application view, and six embedded Lucide icons (a few hundred
  bytes each).
