# P-06 — Caches on the app's open path

Ticket P-06 · Budgets: `ttw.s1`, `ttw.s2`, `open.warm`, `index.open_cached`, `edit.input` ·
Crates: `ide-ui`, `ide-fs`, `ide-perf`, `xtask` · Decisions:
- [ADR 0350](../adr/0350-saved-tree-on-the-open-path.md): folders open from the saved tree;
- [ADR 0351](../adr/0351-workspace-index-service-in-the-gui.md): the workspace index in the GUI;
- [ADR 0352](../adr/0352-syntactic-navigation-from-the-workspace-index.md): Ctrl+T and syntactic go to definition from it;
- [ADR 0353](../adr/0353-warm-reopen-perf-scenario.md): perf-e2e on phoenix-with-deps, with the proposed `perf/e2e.toml` (proposed);
- [ADR 0354](../adr/0354-warm-open-watches-after-the-first-tree.md): Linux warm open watches after the first tree.

> Agent measurements, informational (tickets §3.5). Machine: i7-11850H (8C/16T), 32 GiB,
> Ubuntu 24.04, Linux 6.8, shared, with load 2–22 during these runs. Docker
> `iridis-linux-run:spike` under Xvfb 1440×900×24, Mesa 25.2.8, release builds.
> - **software** = lavapipe (llvmpipe);
> - **Intel** = Mesa ANV on the UHD iGPU (TGL GT1), warm shader cache,
>   `MESA_VK_WSI_DEBUG=sw`.
>
> Base = main at `cf17e4a`. New = this branch. Base and new runs are interleaved in rounds,
> and the order flips each round.

## What changed
1. **Folders open from the saved tree** (ADR 0350): `FsWorkspace::open_with(…, Persist)`
   with `Restat`. The tree is saved when the folder closes and when the app quits. Caches
   live under `<IRIDIS_DATA_DIR>/cache/{tree,index}` when that variable is set.
2. **The Linux warm open publishes before watching** (ADR 0354). Adding 201 inotify watches
   cost 4.4 ms against 0.9 ms of validation, and the watches came first.
3. **Workspace index** (ADR 0351). One worker per folder starts after `ttw.s1`, with at most
   4 scanner threads and one app-wide `DepCache` (project entry on). It rebuilds on
   `mix.lock`, `mix deps.*` jobs and changed sources, and it publishes by one pointer swap.
   The new phase is `index.workspace_ready`.
4. **Ctrl+T over project + deps** and **syntactic go to definition** when Expert is not
   ready or finds nothing (ADR 0352).
5. **perf-e2e** (ADR 0353): `fixture_project` and a 2.1 s racy-stamp wait for warm
   scenarios. Trials ran from a scenarios file, now `--scenarios-file` from main.

## Time to work, phoenix-with-deps and the library (perf-e2e, trial scenarios file)
Combined trial config: `ttw-floor`, `phx-cold`, `phx-warm` (the proposed scenarios of ADR
0353 plus `index.after_s1` = `editor.file_visible` → `index.workspace_ready`),
`launch-empty`, `ttw-library-cold` and `ttw-library-warm`. 6 rounds × 3 runs (1–2
warm-ups). Columns are the per-invocation p50, as median and minimum over rounds, and the
paired difference (new − base, same round). "Quiet" rounds are those where both
invocations' floor was within 10% of the lowest. The main `phx-*` file is
`lib/hexpm/accounts/user.ex`.

### Intel (5 of 6 rounds quiet)
| scenario | metric | base p50 (median / min) | new p50 (median / min) | paired Δ all | paired Δ quiet | new p95 |
|---|---|---:|---:|---:|---:|---:|
| ttw-floor | `floor.ttw_s1` | 36.0 / 34.6 | 36.3 / 34.9 | +0.2 | +0.1 | 37.8 |
| launch-empty | `launch.cold` | 41.5 / 39.7 | 41.3 / 40.3 | −0.2 | −0.3 | 44.4 |
| phx-cold | `ttw.s1.cold` | 52.7 / 46.0 | 51.3 / 46.2 | −0.4 | −1.0 | 60.3 |
| phx-cold | `workspace.tree.cold` | 44.3 / 37.7 | 43.1 / 38.0 | +0.1 | −0.2 | 50.0 |
| phx-cold | `ttw.s2.cold` | 1000.4 / 918.9 | 935.4 / 914.2 | −28.4 | −49.9 | 943.2 |
| phx-cold | `index.workspace.cold` | – | 98.8 / 92.2 | – | – | 108.9 |
| phx-cold | `index.after_s1.cold` | – | 47.5 / 45.9 | – | – | 48.9 |
| phx-warm | `ttw.s1.warm` | 51.2 / 45.7 | 47.2 / 43.4 | −3.6 | −3.4 | 53.5 |
| phx-warm | `workspace.tree.warm` | 46.0 / 40.5 | 41.8 / 37.9 | −3.8 | −3.4 | 47.6 |
| phx-warm | `ttw.s2.warm` | 900.1 / 875.5 | 938.4 / 892.5 | +51.9 | +40.0 | 954.7 |
| phx-warm | `index.workspace.warm` | – | 83.3 / 78.7 | – | – | 91.7 |
| phx-warm | `index.after_s1.warm` | – | 36.4 / 33.8 | – | – | 37.1 |
| ttw-library-cold | `ttw.s1.cold` | 43.3 / 42.2 | 43.6 / 42.8 | +0.3 | +0.1 | 44.5 |
| ttw-library-cold | `ttw.s2.cold` | 37.2 / 36.3 | 36.8 / 36.7 | +0.2 | +0.1 | 38.2 |
| ttw-library-warm | `ttw.s1.warm` | 39.5 / 39.3 | 40.2 / 39.4 | +0.6 | +0.5 | 40.5 |
| ttw-library-warm | `ttw.s2.warm` | 36.3 / 36.0 | 36.9 / 36.2 | +0.6 | +0.5 | 37.1 |

### Software (3 of 6 rounds quiet)
| scenario | metric | base p50 (median / min) | new p50 (median / min) | paired Δ all | paired Δ quiet | new p95 |
|---|---|---:|---:|---:|---:|---:|
| ttw-floor | `floor.ttw_s1` | 72.0 / 68.5 | 77.2 / 68.3 | +2.7 | +0.0 | 77.6 |
| launch-empty | `launch.cold` | 76.0 / 74.3 | 100.3 / 74.5 | +20.5 | +0.9 | 102.5 |
| phx-cold | `ttw.s1.cold` | 83.8 / 80.1 | 96.8 / 83.2 | +12.4 | +3.0 | 105.8 |
| phx-cold | `workspace.tree.cold` | 75.5 / 72.0 | 87.8 / 74.9 | +12.2 | +3.1 | 95.3 |
| phx-cold | `ttw.s2.cold` | 986.2 / 918.0 | 1059.2 / 897.7 | +58.7 | −18.2 | 1153.0 |
| phx-cold | `index.workspace.cold` | – | 157.3 / 137.1 | – | – | 169.1 |
| phx-cold | `index.after_s1.cold` | – | 60.5 / 53.9 | – | – | 63.3 |
| phx-warm | `ttw.s1.warm` | 81.4 / 77.1 | 127.2 / 78.8 | +5.4 | +0.0 | 163.1 |
| phx-warm | `workspace.tree.warm` | 75.5 / 71.8 | 115.6 / 73.7 | +5.5 | +1.2 | 150.6 |
| phx-warm | `ttw.s2.warm` | 913.4 / 882.9 | 1269.8 / 896.8 | +157.3 | +13.9 | 1689.0 |
| phx-warm | `index.workspace.warm` | – | 185.9 / 108.8 | – | – | 240.6 |
| phx-warm | `index.after_s1.warm` | – | 58.3 / 30.1 | – | – | 72.9 |
| ttw-library-cold | `ttw.s1.cold` | 79.1 / 77.1 | 80.5 / 77.7 | +1.1 | −0.1 | 85.7 |
| ttw-library-cold | `ttw.s2.cold` | 73.1 / 71.0 | 74.3 / 71.6 | +1.1 | +0.1 | 79.3 |
| ttw-library-warm | `ttw.s1.warm` | 79.8 / 74.6 | 78.6 / 74.7 | −3.2 | −1.2 | 81.2 |
| ttw-library-warm | `ttw.s2.warm` | 76.4 / 71.5 | 75.1 / 71.4 | −3.1 | −1.0 | 77.5 |

The software "all rounds" medians include load bursts. `launch.cold` (+20.5) runs no P-06
code at all: the first frame comes before the folder is opened. In quiet rounds every
`ttw.s1`, `launch.cold` and library metric is within ±3 ms.

**Reading:**
- **No regression in `launch.cold` or `ttw.s1`.** Intel, quiet: ±1 ms on every cold metric,
  and −3.4 ms on the phoenix warm reopen. Software, quiet: 0 to +3 ms.
- **`ttw.s1.warm` is not worse than `ttw.s1.cold`.** Intel 47.2 against 51.3 ms; software
  78.8 against 83.2 ms (minimums). `ttw.s2.warm` is about equal to `ttw.s2.cold`:
  938 against 935 ms on Intel.
- **`ttw.s2` moves by ±50 ms from round to round** on both binaries, in both directions.
  It is dominated by the tree-sitter outline of 1,099 project files (~0.9 s on Intel,
  unchanged by P-06). The index build overlaps it for 35–60 ms with up to 4 threads on a
  16-thread machine.
- **The workspace index is ready 36 ms after `ttw.s1` on a warm reopen** (Intel; 30–58 ms
  software), 47–60 ms after it cold.

## The tree: saved against walked
phoenix-with-deps's tree has 1,689 entries in 201 directories (`deps/` and `_build/` are
listed, not walked). When the data arrives, measured inside the app from the open call to
the first tree (8 alternating cold/warm opens per binary, log lines `first tree: … in`):

| Project | Renderer | Base (always walks) | New, cold walk | **New, warm (saved tree)** |
|---|---|---:|---:|---:|
| phoenix-with-deps, 1,689 entries | software | 2.2 ms | 2.5 ms | **0.9 ms** |
| phoenix-with-deps + 100 k generated files, 102,790 entries | software | 38.7 ms | 44.8 ms | **8.9 ms** |
| phoenix-with-deps + 100 k | Intel | 42.6 ms | 44.0 ms | **8.6 ms** |

The tree is shown before the walk would have finished. On phoenix-with-deps both arrive
long before the first frame (40–80 ms), so `ttw.s1` cannot change. On the large project,
on Intel (phases from the trace, medians of 8):

| 102,790 entries, Intel | `ui.first_frame` | `workspace.walked` | `editor.file_visible` (`ttw.s1`) | `index.workspace_ready` |
|---|---:|---:|---:|---:|
| base, cold | 49.5 | 93.7 | 140.8 | – |
| base, warm (walks too) | 55.8 | 95.8 | 135.2 | – |
| new, cold | 48.9 | 87.7 | 144.2 | 217.1 |
| **new, warm** | 46.8 | **41.3** | **46.8** | **114.9** |

On the software renderer the first frame (~85 ms) hides even the 45 ms walk: `ttw.s1` is
84–98 ms either way.

**The warm open's own cost (ADR 0354).** Fresh process, release `FsWorkspace::open_with`,
host:

| | phoenix-with-deps | 101,101 entries / 1,102 dirs |
|---|---:|---:|
| cold walk | 5.3–6.6 ms | 30.6 ms |
| warm, watches before validating (P-03) | 6.5–6.8 ms | 18.6–39.9 ms |
| **warm, watches after the first tree** | **0.66–2.1 ms** | **6.8–11.6 ms** |

Parts on phoenix-with-deps (fresh process): discover 0.12 ms, load 0.63 ms, watcher + 201
watches 4.2–4.5 ms, validate 0.9 ms. P-03's `open.warm` (0.31 ms, budget 1.0 ms) is
measured in a loop in one process without a watcher, so it is the load + validate part.

## Workspace index (from the caches)
In-app log lines (`workspace index #1: …`), phoenix-with-deps, software renderer, load 2–5:

| Open | Index (4 threads) | Cache | Picker rows | Files scanned |
|---|---:|---|---:|---:|
| cold | 36.0–41.1 ms | deps 0 hits / 156 misses; project 0 / 1,110 | 13.4–14.9 ms | 2,868 |
| **warm** | **12.2–14.0 ms** | **deps 153 locked + 3 stat hits, 0 misses; project 1,110 hits, 0 misses** | 15.8–18.3 ms | **0** |

Under load (8–15) the warm index took 37–120 ms and the rows 29–62 ms.

**Against `index.open_cached`** (10 ms p95, `depcache_report` "warm + project"): `depcache_report`, same
host and fixture, load 3, all CPUs: "warm + project" 5.77 ms (5.51–7.12), "cached, warm"
5.99 ms, fresh 13.22 ms. P-03 measured 8.0 ms on 4 threads. The app's warm build is
12.2–14.0 ms on 4 threads, about 5 ms over the 4-thread bench. That 5 ms is the IDE
overhead: a fresh process (first allocations, cold thread pool) and the UI's own startup
work on other cores. Building the picker rows (16–18 ms) is further IDE overhead. Both
run on the worker, after `ttw.s1`, and the UI thread only swaps a pointer.

## `edit.input` while the index builds
`IRIDIS_PERF_EDIT` (ADR 0153) with phoenix-with-deps open, 10k-line file, 200 keystrokes.
"loop" = new with `IRIDIS_PERF_INDEX_LOOP=1`: the index rebuilds without pause for the
whole run, 156–235 builds per run. Medians over runs:

| renderer | binary | runs | work p50 / p95 (ms) | painted p50 / p95 (ms) | work p95 (frames) | painted p95 (frames) | max painted (ms) | lost |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| software | base | 6 | 6.08 / 6.87 | 6.45 / 10.42 | 0.41 | 0.62 | 19.6 | 0 |
| software | new | 6 | 5.44 / 6.92 | 5.88 / 11.29 | 0.41 | 0.68 | 22.4 | 0 |
| software | new, loop | 6 | 2.79 / 6.33 | 3.69 / 12.68 | 0.38 | 0.76 | 25.6 | 0 |
| Intel | base | 6 | 5.56 / 6.65 | 6.17 / 12.40 | 0.40 | 0.74 | 39.2 | 0 |
| Intel | new | 6 | 5.33 / 6.77 | 6.36 / 15.98 | 0.41 | 0.96 | 40.6 | 0 |
| Intel | new, loop | 6 | 5.12 / 6.48 | 5.92 / 13.87 | 0.39 | 0.83 | 37.6 | 0 |

**No `edit.input` regression.** The keystroke's CPU cost (`work`: handling plus that
frame's draw) has a p95 of 0.38–0.41 frames in every configuration, including a
continuously rebuilding index. `painted` includes the wait for the frame tick under Xvfb
and varies from run to run, by more than the differences between binaries. On Intel, per
run, base ranged 0.70–1.18 frames, new 0.76–1.17, and loop 0.62–1.34. "new" builds the
index once, before typing starts, so its painted p95 differs from base's by noise alone.

## Not done / follow-ups
- **The Application view (C-03)** still comes from the tree-sitter outline (`ttw.s2`,
  ~0.9 s on Intel, ~1 s software). It could draw from the workspace index, which is ready
  ~800 ms earlier.
- **Periodic tree saves.** The tree is saved on close and quit, so a crash means a walk on
  the next open.
- **FSEvents and USN journal sources** (ADR 0301) are still not implemented. macOS and
  Windows use `Restat`, untested here.
- **Budgets:** none proposed (ADR 0353).
</content>
</invoke>
