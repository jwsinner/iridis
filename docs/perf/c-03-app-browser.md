# C-03 application browser: performance

Measured 2026-12-18 on the shared Linux machine (16 cores, Ubuntu 24.04; load average
2–23 from other lanes during the runs). Decisions: ADRs 0420–0424.

Release builds of main (e2445f2) and this branch (main merged), Docker
`iridis-linux-run:spike`, Xvfb `-noreset`, a fresh copy of the project for every cold
run and a fresh data directory, the toolchain on `PATH`. Every comparison is **paired**:
one container, main and branch launches alternating, the order flipped every pair; the
"paired" column is the median of (branch − main) over the pairs, and "slower" counts the
pairs where the branch was slower. Software is llvmpipe; Intel is the UHD iGPU (ANV,
`MESA_VK_WSI_DEBUG=sw`, warm shader cache). All times are ms from launch
(`IRIDIS_TRACE_LAUNCH_UNIX_NS`), as perf-e2e measures them.

## Launch to the browser populated (`app.browser_ready`)

`app.browser_ready` is marked when the folder's first model is applied to the view; with
the test tree it now marks `ttw.s2` (ADR 0420). Library and umbrella opened trusted
(`IRIDIS_TRUST_FOR_PERF=1`), phoenix-with-deps restricted (as its perf-e2e scenarios).
Warm: two priming launches (the file, then the session), then each run reopens the same
copy and data directory (saved tree, index caches, session restore).

| Fixture | State | Renderer | n | `app.browser_ready` p50 / p95 | after `ttw.s1` (p50) | after the index (p50 / max) |
|---|---|---|---:|---:|---:|---:|
| library | cold | software | 15 | 118.4 / 133.9 | 26.5 | 0.16 / 0.27 |
| library | cold | Intel | 10 | 87.0 / 99.4 | 33.4 | 3.2 / 7.8 |
| library | warm | software | 15 | 113.6 / 131.6 | 21.4 | 0.17 / 0.69 |
| phoenix-with-deps | cold | software | 10 | 139.0 / 154.4 | 57.6 | 3.4 / 3.7 |
| phoenix-with-deps | cold | Intel | 10 | 127.1 / 134.4 | 74.8 | 6.0 / 23.2 |
| phoenix-with-deps | warm | software | 10 | 112.9 / 139.3 | 32.7 | 3.3 / 5.7 |
| phoenix-with-deps | warm | Intel | 10 | 88.3 / 91.4 | 42.4 | 3.9 / 4.5 |
| umbrella-with-deps | cold | software | 5 | 107.0 / 111.0 | 28.3 | 2.7 / 2.9 |

"After the index" is `app.browser_ready` − `index.workspace_ready`: the model build on the
background executor plus the swap. On phoenix-with-deps (1,262 modules, 6,818 functions) the build takes ~3 ms (release; 17–22 ms in a debug build).
The browser is populated within `ttw.s2` cold on every fixture: by construction, since
`ttw.s2` waits for it.

## `ttw.s2` moved (not comparable with earlier numbers)

Main marks `ttw.s2` when the tree-sitter outline of every project file (parsed on the
prefetch thread after the walk) and the test tree are in; the branch when the
Application view shows the workspace index (project and `deps/`) and the test tree is in.

| Fixture | State | Renderer | main `ttw.s2` p50 | branch `ttw.s2` p50 | paired | slower |
|---|---|---|---:|---:|---:|---:|
| library | cold | software | 82.7 | 118.4 | +34.7 | 15 / 15 |
| library | cold | Intel | 46.8 | 87.0 | +38.7 | 10 / 10 |
| library | warm | software | 91.9 | 113.6 | +20.9 | 15 / 15 |
| phoenix-with-deps | cold | software | 903.2 | 139.0 | −764.9 | 0 / 10 |
| phoenix-with-deps | cold | Intel | 956.8 | 127.1 | −830.1 | 0 / 10 |
| phoenix-with-deps | warm | software | 942.3 | 112.9 | −820.3 | 0 / 10 |
| phoenix-with-deps | warm | Intel | 911.2 | 88.3 | −824.6 | 0 / 10 |
| umbrella-with-deps | cold | software | 470.9 | 107.0 | −362.9 | 0 / 5 |

On the library, main's outline (12 files) was ready before the first frame, while the
index worker starts after `ttw.s1` (ADR 0351) and publishes 21–33 ms later; the branch's
stage 2 is that much later but now includes `deps/` and the jump-to-module index. On
phoenix-with-deps and the umbrella, stage 2 is 6–10× sooner: the outline parsed 1,110
files on one thread; the index reads its caches or builds on all cores. `ttw.s2` has no
budget yet (tickets.md §3.2).

## No regression in `launch.cold`, `ttw.s1`, `edit.input`

`index.workspace_ready` is unchanged as well (paired medians −8.7 to +1.9 ms in the
tables' runs).

| Metric | Renderer | pairs | main p50 | branch p50 | paired | slower |
|---|---|---:|---:|---:|---:|---:|
| `launch.cold` (empty folder) | software | 30 | 88.2 | 85.1 | −1.02 | 12 / 30 |
| `launch.cold` (empty folder) | Intel | 30 | 52.5 | 53.0 | −0.81 | 13 / 30 |
| `ttw.s1` (library, cold) | software | 40 | 176.1 | 170.3 | −0.15 | 20 / 40 |
| `ttw.s1` (library, cold) | Intel | 30 | 54.8 | 53.8 | −1.33 | 14 / 30 |
| `ttw.s1` (phoenix-with-deps, cold) | software | 10 | 82.9 | 81.4 | −0.45 | 4 / 10 |
| `ttw.s1` (phoenix-with-deps, cold) | Intel | 10 | 50.7 | 51.4 | −1.52 | 3 / 10 |

(The software `ttw.s1` run was at load average ~23; an earlier 30-pair run at lower load
gave +2.83 ms, 16 / 30. Both are inside the spread of the same binary.)

**`edit.input`** (`IRIDIS_PERF_EDIT`, a 10,000-line file generated in
phoenix-with-deps `lib/` so it is a project file: every typing pause sends its outline to
the Application view; typed while the index builds; medians of the per-run values):

| Renderer | Binary | runs | work p50 / p95 | painted p50 / p95 | painted p95 (frames) | lost |
|---|---|---:|---:|---:|---:|---:|
| software | main | 3 | 6.41 / 7.23 | 6.72 / 11.37 | 0.68 | 0 |
| software | branch | 3 | 2.68 / 6.92 | 3.82 / 12.49 | 0.75 | 0 |
| Intel | main | 9 | 3.70 / 6.66 | 6.17 / 16.53 | 0.99 | 0 |
| Intel | branch | 9 | 4.55 / 6.36 | 6.10 / 15.29 | 0.91 | 0 |

Per-run values are bimodal on this machine (work p50 ~2.6 or ~6 ms in both binaries), so
p50s move between runs; p95 work and painted frames agree. The branch does on the UI
thread what main's outline patch did on each pause (compare the outline, store it), then
builds the model off the thread.

**`ttw.s3`** (library, trusted, Expert from a shared cache, 12 pairs, software, load
average ~20): main p50 3,894 ms, branch 4,045 ms, paired median −83 ms, branch slower in
3 / 12; both have a tail to 10 s and more under load. Before `ttw.s3` the branch only adds
the `minQueryLength` setting notification and takes the probe's module names from the
index.

## perf-e2e trial (ADR 0424)

`--scenarios-file` with ADR 0424's text, `--runs 5`, llvmpipe, one invocation per
binary (load average 16–23), p50 / p95 ms:

| Scenario | Metric | main | branch |
|---|---|---:|---:|
| ttw-library-cold | `ttw.s1.cold` | 88.0 / 108.8 | 93.1 / 103.0 |
| ttw-library-cold | `ttw.s2.cold` | 80.6 / 100.7 | 120.3 / 136.1 |
| ttw-library-cold | `app.browser.cold` | – | 120.3 / 136.1 |
| ttw-phoenix-cold | `ttw.s1.cold` | 89.0 / 92.1 | 86.7 / 91.9 |
| ttw-phoenix-cold | `ttw.s2.cold` | 959.7 / 1003.3 | 146.4 / 151.7 |
| ttw-phoenix-cold | `app.browser.cold` | – | 146.4 / 151.7 |
| ttw-phoenix-warm | `ttw.s2.warm` | 966.8 / 984.5 | 120.0 / 122.2 |
| ttw-phoenix-warm | `app.browser.warm` | – | 120.0 / 122.2 |

The main binary was built in the same target directory after the branch, so it links
the branch's `ide-perf` (one more `Phase` variant, unused by main); its `ide-ui` is
main's.

## Reproduce
```sh
# Scripts used (not committed): a loop in iridis-linux-run:spike running
#   IRIDIS_DATA_DIR=<d> IRIDIS_TRACE=<t.json> IRIDIS_TRACE_LAUNCH_UNIX_NS=$(date +%s%N) \
#   IRIDIS_TRACE_EXIT_AFTER=editor.file_visible,index.syntactic_ready,index.workspace_ready[,app.browser_ready] \
#   iridis <copy> [<copy>/lib/...]
# alternating main and branch binaries; first ts of each phase from the trace.
# edit.input: IRIDIS_PERF_EDIT=<out.json> IRIDIS_PERF_EDIT_LINES=10000 IRIDIS_PERF_EDIT_DIR=<copy>/lib
# perf-e2e with the proposed scenarios (ADR 0424):
cargo xtask perf-e2e --exe target/release/iridis --scenarios-file <copy of perf/e2e.toml with ADR 0424> \
  --scenario ttw-library-cold,ttw-phoenix-cold,ttw-phoenix-warm
```
