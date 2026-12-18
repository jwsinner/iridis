# C-15 remove a dependency: performance

Measured 2026-12-18 on the shared Linux machine (i7-11850H, 16 threads, Ubuntu 24.04).
The load average was 11–30 from other lanes during the runs. Elixir 1.20.5 / OTP 29.2.
Decisions are in ADRs 0440–0445. C-15 adds no budget: planning runs off the UI thread,
like C-12's.

## Planning, lock prediction and usage check

`cargo run --release -p ide-hex --example remove_cost -- <project> 50 <deps…>`. It builds
the workspace index first, as the GUI's worker does (2,868 files, 18 ms). Then each
iteration runs:
- `plan_remove` on the root `mix.exs`;
- `ProjectDeps::load` + `removal_effect` (the lock);
- the usage check: `dep_modules` and `project_files` from the index table, then
  `find_usages`.

phoenix-with-deps (hexpm: 2.6 KB `mix.exs`, 156 locked packages, 1,110 project files),
50 iterations, load average 30 (all times in ms):

| Dependency | `plan_remove` p50 / p95 | lock p95 | usage p50 / p95 | modules | references (files) | lock effect |
|---|---:|---:|---:|---:|---:|---|
| phoenix | 1.79 / 2.49 | 2.22 | 20.1 / 24.2 | 94 | 327 (86) | stays: phoenix_live_reload and phoenix_live_view need it |
| plug | 2.95 / 3.53 | 3.02 | 28.0 / 32.6 | 64 | 261 (66) | stays: bandit, phoenix and 9 others need it |
| mox | 3.42 / 3.63 | 3.11 | 30.9 / 32.3 | 5 | 102 (46) | leaves: mox |
| bcrypt_elixir | 3.20 / 3.52 | 3.03 | 28.5 / 32.5 | 4 | 10 (7) | leaves: bcrypt_elixir |
| oban | 1.93 / 3.44 | 2.98 | 21.9 / 27.2 | 75 | 420 (96) | leaves: oban |

- **Under lighter load** (load average 21–23, earlier the same day): `plan_remove` p50
  1.6 ms (p95 1.7–2.8), lock p95 1.4–2.3 ms, usage p50 ~17 ms (p95 17.3–24.9).
- **A tree-sitter parse of every project file**, the first version, took 85–820 ms on the
  same dependencies. The lexer (ADR 0441) finds the same counts, which served as a
  cross-check.
- **The plan** is two tree-sitter parses of `mix.exs`: the analysis, then the
  re-analysis that proves the result (ADR 0440).

**In the GUI** (debug build, Xvfb, `fixtures/phoenix` with its deps fetched from the
offline Hex mirror, 25 project files indexed), from the `hex.remove:` log line:

| Dependency | plan | lock | usage | modules | references |
|---|---:|---:|---:|---:|---:|
| jason | 1.30–1.57 | 0.07–0.09 | 0.49–0.64 | 26 | 2 in 2 files (stays: esbuild needs it) |
| tailwind | 1.52 | 0.07 | 0.47 | 4 | 1 in 1 file (`config/dev.exs`) |
| lazy_html | 1.47 | 0.08 | 0.53 | 6 | 0 (4 entries leave the lock) |

The whole analysis runs in one background task when the view opens. The view shows
"Planning…" until it lands, which takes a frame or two.

## The Mix step

- `mix deps.unlock --unused` took 0.4 s in the GUI on `fixtures/phoenix` (exit 0, from the
  job record). `mix deps.clean tailwind` then took about 0.4 s as a second queued job.
- In the gated test (`c15_remove_unlocks_unused_and_keeps_what_others_need`, two BEAM
  starts under load 20+) the unlock took 8.0 s.
- `DepTransaction::begin` (the snapshot of `mix.exs` and `mix.lock`) took ~0.1 ms.
- Removing never contacts the network.

## Startup and editing: no regression

C-15 adds nothing to the open path except:
- one key binding (`CloseRemove`, Escape in the remove view);
- one extra embedded icon (`package-minus`, ~300 bytes of SVG);
- an `Option<Arc<ProjectDeps>>` kept from the deps reload that already ran.

The PACKAGES rows gain one button and a context-menu builder, built only when the menu
opens.

Release builds of main (c0a73e6) and this branch (main merged), Docker
`iridis-linux-run:spike`, Xvfb `-noreset`, a fresh data directory and project copy per
launch, `IRIDIS_TRUST_FOR_PERF=1`, the library fixture for `ttw.s1`. The runs are paired:
one container, main and branch alternating, the order flipped every pair. "Paired" is the
median of (branch − main) over the pairs. Software is llvmpipe. Intel is the UHD iGPU
(ANV, `MESA_VK_WSI_DEBUG=sw`, warm shader cache).

All times are ms from launch (`IRIDIS_TRACE_LAUNCH_UNIX_NS`), 40 pairs per row:

| Renderer | Metric | Round | main p25 / p50 | branch p25 / p50 | paired (median) | branch slower |
|---|---|---|---:|---:|---:|---:|
| Intel | `launch.cold` (`ui.first_frame`, empty folder) | A, load 28–30 | 95.1 / 109.6 | 97.6 / 124.5 | +13.29 | 23 / 40 |
| Intel | `launch.cold` | B, load 32–40 | 86.2 / 139.8 | 83.8 / 143.8 | +1.59 | 20 / 40 |
| Intel | `ttw.s1` (`editor.file_visible`, library) | A, load 17–28 | 49.8 / 52.5 | 50.4 / 52.9 | −0.16 | 19 / 40 |
| llvmpipe | `launch.cold` | A | 181.4 / 257.7 | 185.1 / 257.4 | −16.94 | 17 / 40 |
| llvmpipe | `launch.cold` | B | 201.4 / 261.8 | 205.3 / 266.7 | +17.55 | 21 / 40 |
| llvmpipe | `ttw.s1` | A | 207.4 / 247.2 | 218.4 / 269.0 | +9.49 | 22 / 40 |

- **The load was high** (another lane compiling, load average 17–40). Single launches
  varied by 100 ms or more, and llvmpipe shared the CPU with the compilers.
- **Rounds A and B disagree in sign** for the same binary pair, and the branch is slower
  in 17–23 of 40 pairs: a coin flip, with no systematic shift.
- **The phases before the first frame differ by less than 1 ms at the paired median** in
  round B on Intel: `ui.app_init` +3.2 (25/40), `ui.window_opened` +0.56 (20/40),
  `workspace.walked` +0.85 (20/40). C-15 adds only one key binding on that path.
- **The quietest measurement is Intel `ttw.s1`:** 52.5 ms (main) against 52.9 ms (branch)
  at p50, paired −0.16 ms. That matches the change: nothing new is on the open path.
- An earlier 20-pair round at load 18–29 is consistent with this (paired +0.25 and +4.40
  ms for `launch.cold`, slower in 10/20 pairs).

`edit.input` (10,000 lines typed into `lib/hexpm/accounts/user.ex` of phoenix-with-deps
while the index builds, `IRIDIS_PERF_EDIT`; 3 runs per binary per renderer; medians of
the per-run percentiles):

| Renderer | Binary | Work p50 / p95 (ms) | Painted p50 / p95 (ms) | Lost |
|---|---|---:|---:|---:|
| llvmpipe | main | 4.48 / 6.91 | 4.90 / 13.82 | 0 |
| llvmpipe | branch | 4.79 / 6.95 | 5.17 / 9.64 | 0 |
| Intel | main | 5.00 / 6.80 | 15.23 / 20.22 | 0 |
| Intel | branch | 4.89 / 6.95 | 15.64 / 19.60 | 0 |

Per-run work p95 was 5.26–7.78 ms for main and 6.52–7.69 ms for the branch. The editor is
untouched by C-15.

## Reproduce

```sh
cargo run --release -p ide-hex --example remove_cost -- <phoenix-with-deps> 50 phoenix plug mox bcrypt_elixir oban
cargo test -p ide-hex --test remove
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test fetch -- --ignored --nocapture c15_
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test elixir -- removals_keep_formatted
# paired launches and edit.input: as in docs/perf/c-14-toolchain.md and c-03-app-browser.md
# (IRIDIS_TRACE_EXIT_AFTER=ui.first_frame / editor.file_visible; IRIDIS_PERF_EDIT=<out.json>
#  IRIDIS_PERF_EDIT_LINES=10000 IRIDIS_PERF_EDIT_DIR=<project>/lib)
```
