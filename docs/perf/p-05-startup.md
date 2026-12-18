# P-05 — Startup critical path on a real GPU

Ticket P-05 · Budgets: `ttw.s1`, `launch.cold`; floor redefined · Crates: `ide-index`,
`ide-ui`, `xtask`, `ide-perf` · Decisions:
- [ADR 0330](../adr/0330-highlighting-without-query-compile.md): highlighting without a query compile;
- [ADR 0331](../adr/0331-perf-e2e-gpu-mode.md): perf-e2e GPU mode;
- [ADR 0332](../adr/0332-floor-without-ide-work.md): the floor without IDE work, plus the proposed `perf/e2e.toml`;
- [ADR 0333](../adr/0333-gpui-startup-breakdown.md): GPUI startup breakdown, Xvfb `-noreset`.

> Agent measurements, informational (tickets §3.5). Machine: i7-11850H (8C/16T), 32 GiB,
> Ubuntu 24.04, Linux 6.8. Docker `iridis-linux-run:spike` under Xvfb 1440×900×24. Mesa
> 25.2.8. Release builds. **Every number says which renderer it came from:**
> - **software** = lavapipe (`llvmpipe (LLVM 20.1.2, 256 bits)`);
> - **Intel** = Mesa ANV on the UHD iGPU (`Intel(R) UHD Graphics (TGL GT1)`), presenting
>   through `MESA_VK_WSI_DEBUG=sw` because Xvfb has no DRI3.
>
> "Warm" and "cold" refer to Mesa's on-disk shader cache. The host is shared, with load
> 11–37 during these runs. Base and new runs are interleaved, and p50 / p95 are given.

## What changed
1. **No query compile** (ADR 0330). tree-sitter's `Query::new` on `highlights.scm` costs
   82–180 ms. It is replaced by Rust rules over the syntax tree. The output is identical to
   the query engine, which is kept as a test-only oracle:
   - 115 fixture files, 2,773 window comparisons;
   - 2,868 phoenix-with-deps files, 19,844 comparisons;
   - a snippet that exercises all 48 patterns.

   The highlight-preparation thread is removed.
2. **The floor is the platform** (ADR 0332): exec, GPUI init, one window with one line of
   text, and its first frame.
3. **perf-e2e renders on the GPU on request** (ADR 0331): `--gpu software|intel|system` and
   `--shader-cache warm|cold`. The adapter is recorded and checked.
4. **The harness's Xvfb runs with `-noreset`** (ADR 0333). Before, every GUI run that
   started right after another waited 7–8 ms for the X server to regenerate.

Before = main at the lane's start (`9198ecf`). The base binary was built from it plus the bench-only baseline commit. After = this branch.

## Highlighting (instruction counts, `cargo xtask bench instr --package ide-index`)

| Bench | Before (Ir) | After (Ir) | Change |
|---|---:|---:|---:|
| `highlight_cold.first_screen_3k`: first highlight in a process (preparation + `Highlighter::new` + 60 lines) | 1,138,557,262 | 654,431 | −99.94% |
| `highlight.window_60_lines`: steady state, per edit | 2,930,521 | 702,302 | −76.0% |
| `highlight.heex_component`: `~H` file | 917,893 | 190,885 | −79.2% |
| `keystroke_editor_path`: edit + reparse + highlight | 10,419,139 | 6,995,049 | −32.9% |

All other benches are within ±0.06%.

| Wall clock (release) | Before | After |
|---|---:|---:|
| startup highlight preparation (`prepare_highlighting`) | 82–180 ms | 22–26 µs |
| 60-line window | 280–338 µs | 50–57 µs |

## Startup, interleaved launches (Xvfb `-noreset`, n=60 each, p50 / p95 ms)

The base and new binaries ran alternately in one container: the floor, then an empty folder,
then the library fixture with `lib/sample_bank/account.ex`, each with fresh app data. The
"before" floor is the old definition: launch → the later of first frame and highlighted.

| Renderer | Metric | Before | After |
|---|---|---:|---:|
| Intel, warm cache | floor | 111.1 / 159.4 | **46.7 / 68.1** |
| | `launch.cold` | 54.5 / 82.9 | 52.7 / 78.0 |
| | `ttw.s1.cold` | 115.7 / 169.2 | **57.1 / 88.2** |
| | `ttw.s1` − floor (p50) | 4.6 | 10.4 |
| software, warm cache | floor | 101.3 / 154.3 | 84.2 / 118.6 |
| | `launch.cold` | 94.7 / 137.3 | 91.1 / 133.0 |
| | `ttw.s1.cold` | 105.9 / 155.2 | 93.5 / 146.5 |
| | `ttw.s1` − floor (p50) | 4.6 | 9.3 |

On the GPU, the file now shows ~10 ms after the platform floor, where before it showed after
the query compile. The "before" gap was small only because the old floor contained the
compile.

## Startup, `cargo xtask perf-e2e` (scenarios as in `perf/e2e.toml`, `-noreset` harness, p50 / p95 ms)

| Renderer | Metric | Before | After | n |
|---|---|---:|---:|---:|
| Intel, warm | `floor.ttw_s1` | 104.4 / 159.2 | 57.7 / 74.6 | 60 |
| | `launch.cold` | 52.1 / 74.7 | 49.0 / 73.6 | 60 |
| | `ttw.s1.cold` | 105.9 / 160.6 | 51.0 / 75.7 | 60 |
| | `ttw.s2.cold` | 47.2 / 69.8 | 43.6 / 64.9 | 60 |
| software, warm | `floor.ttw_s1` | 114.6 / 167.0 | 82.1 / 111.5 | 60 |
| | `launch.cold` | 110.6 / 153.2 | 94.1 / 135.7 | 60 |
| | `ttw.s1.cold` | 105.1 / 150.8 | 92.3 / 131.4 | 60 |
| Intel, cold cache | `floor.ttw_s1` | 257.1 / 351.9 | 217.6 / 332.0 | 30 |
| | `launch.cold` | 214.1 / 265.0 | 210.4 / 305.1 | 30 |
| | `ttw.s1.cold` | 223.5 / 306.7 | 220.7 / 314.6 | 30 |

`ttw-floor` runs first in each invocation, and its new runs came out a few ms slower than
the interleaved measurement above (57.7 vs 46.7 on Intel). The first scenario after a
container start pays for a cold CPU and caches. On Intel, `ttw.s1.cold` p50 is below the
floor here for that reason. Use the interleaved table for floor comparisons. With a cold
shader cache, ANV compiles every pipeline (~170 ms) and dominates both binaries. No Elixir
was on `PATH`, so `ttw.s3`/`s4` were skipped.

Before the Xvfb fix, the same comparison (n=40) gave these new-binary numbers:
- Intel warm: `floor.ttw_s1` 54.1 / 71.9, `ttw.s1.cold` 65.6 / 82.5;
- software: `floor.ttw_s1` 100.2 / 142.6, `ttw.s1.cold` 99.2 / 145.1.

## Where the GPU floor goes (Intel, warm; ADR 0333 has the method)

| Part | p50 ms |
|---|---:|
| exec + dynamic loading | 2.0 |
| GPUI `Application::new` | ~6: text system 1.6, worker threads 0.5, X11 + xkb 0.8, compose table 1.7 |
| `wgpu::Instance::new` + adapters | 5.0 |
| `vkCreateDevice` (ANV + kernel) | 13.0 |
| naga: GPUI's WGSL translated twice | 7.1 |
| pipelines from Mesa's cache | 6.8 |
| surface, swapchain, rest | ~4 |
| first frame of one line | 1.1 |
| **floor** | **42.5 / 66.5** |

What the IDE adds on top (~10 ms):
- gpui-component init: 1.6 ms;
- the language config: 0.5 ms;
- `Workspace::new`: 1.3 ms;
- the workspace's first frame: ~6 ms (layout, shaping and rasterising the file, tree and
  status bar).

The walk, outline and file read finish on the prefetch thread before the window does.
GPUI's own costs and the upstream recommendations are in ADR 0333. The two largest are
translating the WGSL once and off the critical path (~6 ms), and creating the device in
parallel with platform init (up to ~6 ms).

## Reproduce
```sh
# GPU, warm driver cache (Docker; gids of the host's render and video groups):
docker run --rm --device /dev/dri --group-add 993 --group-add 44 ... iridis-linux-run:spike \
  cargo xtask perf-e2e --exe /t/release/iridis --gpu intel --shader-cache warm \
  --scenario ttw-floor,launch-empty,ttw-library-cold --runs 10
# software (default): drop --gpu; cold driver cache: --shader-cache cold
cargo xtask bench instr --package ide-index      # highlight instruction counts
cargo test -p ide-index --lib oracle             # rules == query engine (phoenix-with-deps
                                                 # after `cargo xtask fixtures fetch phoenix-with-deps`)
```
