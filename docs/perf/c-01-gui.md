# C-01 GUI lane — performance before and after

Branch `ticket/c-01-gui`: trust flow (ADRs 0190, 0191), the provisional → probed
Application view (0192), `FsWorkspace` in the GUI (0193), and pickers on
`QuickOpen`/`CommandPalette` (0194). These numbers compare the release `iridis` binary built
at the start of the lane ("base", main at the time) with the binary at the end ("new").
Both binaries were built in `iridis-linux-build:spike` and run under Xvfb in
`iridis-linux-run:spike`. The runs were interleaved: base, new, base, new.

**Machine (Tier 0, informational):** Intel i7-11850H, 16 threads, Linux 6.8, software
rendering under Xvfb. Other agents' builds shared the machine, so single runs vary by ±20%
and a few runs hit 2–3× outliers (shown as p95). Compare p50s across pairs of runs, not
single values.

## End-to-end (`cargo xtask perf-e2e`, `perf/e2e.toml`, fixture `library`)

Two interleaved rounds (f1, f2), p50 in ms. "×floor" is the p50 divided by `floor.ttw_s1`
from the same round.

| Metric | base f1 | new f1 | base f2 | new f2 | Budget |
|---|---:|---:|---:|---:|---|
| `floor.ttw_s1` | 88.9 | 86.3 | 86.7 | 87.9 | – |
| `launch.cold` (empty folder) | 92.1 | 91.8 | 89.8 | 91.1 | ≤ 500 ms: ok |
| `ttw.s1.cold` | 113.3 (1.27×) | 100.6 (1.16×) | 114.3 (1.32×) | 103.2 (1.17×) | – |
| `ttw.s2.cold` | 106.8 | 93.5 | 107.2 | 95.0 | – |
| `ttw.s3.cold` (IDE part) | 3119 (2.5) | 3250 (2.5) | 3679 (2.6) | 3208 (2.4) | – |
| `ttw.s4.cold` (IDE part) | 663 (2.4) | 659 (2.5) | 679 (2.6) | 704 (2.4) | – |
| `ttw.s1.warm` | 244.2* | 132.8* | 110.2 | 104.9 | – |
| `ttw.s2.warm` | 233.9* | 123.1* | 99.6 | 97.4 | – |
| `ttw.s3.warm` (IDE part) | 2805 (4.3) | 2410 (5.9) | 2452 (2.6) | 2400 (2.5) | – |
| `ttw.s4.warm` (IDE part) | 545* (4.4) | 203 (5.8) | 194 (2.5) | 183 (2.4) | – |

\* Round f1's warm scenario hit load from another build: 2 of 5 runs were 2–3× slower for
both binaries. Round f2 is clean.

`ttw.s3`/`s4` are dominated by the toolchain (`mix`/Expert start-up). The "IDE part" is
the time outside the toolchain intervals, and it matches base (about 2.5 ms).

### A regression found and fixed on the way

The first measurement of the new binary showed `ttw.s1.warm` about 10–20 ms slower, and the
IDE part of `ttw.s3`/`s4` 2.5 → 6–11 ms. Traces of six warm runs per binary pointed to
`toolchain.resolve.start`, which had moved from 2.5 ms to 6.6–47 ms, with `ui.app_init`
moving the same way. The cause was the perf-only trust switch (ADR 0190). It created a
throwaway trust *file*, and `TrustStore::trust` writes that file with an fsync on the main
thread before the toolchain thread starts. A user's trusted folder only reads the store at
startup, so the cost existed only in perf runs, but it still distorted the numbers. The perf
store is now in memory. After the fix, the medians of six warm runs each:

| Mark (ms from launch) | base | new |
|---|---:|---:|
| `toolchain.resolve.start` | 2.4 | 2.5 |
| `ui.app_init` | 14.0 | 14.1 |
| `ui.window_opened` | 94.2 | 94.0 |
| `workspace.walked` | 95.3 | 95.3 |
| `ui.first_frame` = `editor.file_visible` | 105.2 | 102.9 |
| `lsp.expert_spawned` | 187.4 | 190.7 |

## Real fixtures (A-03, `cargo xtask fixtures fetch`)

The fixtures were verified by `cargo xtask fixtures fetch phoenix-with-deps
umbrella-with-deps large-file-10k large-file` (all "up to date" against the manifest). For
each run, the folder was opened trusted (perf switch) with one file, and the run exited
once that file was visible and the syntactic index was ready. Values are medians of 5 runs,
in ms from launch.

| Fixture (file opened) | Binary | `ui.window_opened` | `workspace.walked` | `ui.first_frame` = `editor.file_visible` (`ttw.s1`) | `index.syntactic_ready` (`ttw.s2`) |
|---|---|---:|---:|---:|---:|
| `phoenix-with-deps` (`lib/hexpm.ex`), 5,333 files | base | 98.1 | 99.3 | 107.3 | 1164.7 |
| | new | 100.6 | 102.0 | 109.2 | 1185.2 |
| `umbrella-with-deps` (`apps/elixir_ls_utils/lib/field.ex`) | base | 116.0 | 117.1 | 126.0 | 624.5 |
| | new | 109.5 | 110.6 | 118.9 | 603.7 |
| `large-file-10k` (`large_file_10k.ex`) | base | 105.6 | 106.2 | 129.6 | 106.7 |
| | new | 109.2 | 109.7 | 117.2 | 110.0 |
| `large-file` (`large_file_50k.ex`) | base | 108.2 | 109.6 | 121.1 | 450.5 |
| | new | 93.6 | 95.5 | 107.9 | 436.0 |

All the differences are within the machine's noise. The `FsWorkspace` handover (ADR 0193)
costs nothing measurable: `workspace.walked` stays about 1 ms after `ui.window_opened`.
`deps/` and `_build/` are lazy, so phoenix-with-deps walks only the project's own files
before the first frame.

## Editor (`IRIDIS_PERF_EDIT`, ADR 0153)

The in-app driver uses `ide_index::testgen::large_file`, the generator behind the
`large-file-10k`/`large-file` fixtures. Three interleaved rounds:

| Round | Binary | 10k `edit.open` p50 / p95 | 10k `edit.input` painted p50 / p95 | 50k open p50 / p95 | 50k input painted p95 |
|---|---|---:|---:|---:|---:|
| f | base | 10.66 / 18.38 | 3.12 / 13.50 | 22.25 / 26.39 | 11.86 |
| f | new | 12.32 / 20.08 | 3.06 / 13.22 | 18.36 / 20.09 | 12.97 |
| g1 | base | 13.20 / 20.45 | 3.15 / 13.61 | 19.11 / 19.66 | 13.78 |
| g1 | new | 10.04 / 17.94 | 2.51 / 13.31 | 19.06 / 19.63 | 12.87 |
| g2 | base | 21.93 / 25.17 | 6.55 / 10.81 | 19.26 / 27.87 | 13.48 |
| g2 | new | 10.75 / 18.38 | 6.20 / 12.95 | 20.52 / 23.51 | 12.53 |

`edit.input` stays inside one frame (painted p95 ≤ 13.6 ms at 60 Hz). For 10k `edit.open`,
p95 is about 18–20 ms for **both** binaries on this shared machine, over the 16 ms budget.
This is not a change from base: the load, insert and draw phases are each ≤ 3.5 ms at p95,
and the rest is frame-pacing wait under Xvfb. The CI Linux runner (`perf.yml`) is the
reference for the budget.

## Quick-open on 50k candidates (ADR 0194)

`picker::tests::keystrokes_allocate_nothing_after_warmup` checks that, after one warm-up
pass, every keystroke allocates nothing with `assert_allocs!(0, …)`. This covers the
matcher update and the highlights for 20 visible rows, over 50k synthetic candidates
(20k paths, 30k symbols), and also covers the command palette.

`picker::tests::quick_open_keystroke_time_on_50k` (ignored by default) measures the same
work in release, `cargo test -p ide-ui --release -- --ignored --nocapture
quick_open_keystroke_time`: 570 keystrokes, **p50 1.62 ms, p95 3.40 ms, max 5.32 ms**
(budget p95 ≤ 16 ms). The matcher is ide-search's B-04 engine, so its numbers on the corpus
built from `phoenix-with-deps` sources are in `docs/perf/b-04-quickopen.md`.

## After merging main 74e4c19 (ide-index reparse fix), and after project search

These runs compare the branch head after the merge ("new") with a release build of
`origin/main` 74e4c19 ("main"), so the ide-index change is in both. Project search
(ADR 0195) is in "new"; its panel is created on first use. Machine load was higher than in
the runs above (load average 3–7).

| Metric (p50, ms) | main | new |
|---|---:|---:|
| `floor.ttw_s1` | 84.7 | 86.2 |
| `launch.cold` | 87.2 | 88.0 |
| `ttw.s1.cold` | 108.6 | 112.6 |
| `ttw.s2.cold` | 96.8 | 101.4 |
| `ttw.s1.warm` | 107.4 | 174.9* |

\* That warm run of "new" overlapped a load spike: its `ttw.s3.warm` doubled to 5.6 s as
well, and the toolchain does not depend on the GUI.

Warm traces with the two binaries **alternated run by run** (8 each, medians):

| Mark | main | new |
|---|---:|---:|
| `process.start` | 4.9 | 2.1 |
| `toolchain.resolve.start` | 6.2 | 2.5 |
| `ui.app_init` | 26.1 | 14.3 |
| `ui.first_frame` = `editor.file_visible` | 111.1 | 102.0 |

When the same binaries ran in blocks (six runs of one, then six of the other), the
*branch* was the one with `process.start` at about 5 ms and `ui.app_init` at about 27 ms.
These slow-start runs move between binaries from session to session. They already show at
`process.start`, before any of `main()` runs, so they come from the environment (the
loader and the scheduler under load), not from code.

Editor driver, three interleaved runs with the original base, main and new:

| Binary | 10k open p50 / p95 | 10k input painted p50 / p95 | 10k input work p95 | 50k open p50 / p95 | 50k input painted p95 |
|---|---:|---:|---:|---:|---:|
| base | 18.60 / 24.29 | 6.17 / 10.76 | 6.71 | 21.14 / 22.66 | 12.32 |
| main | 16.53 / 27.29 | 6.20 / 10.91 | 6.59 | 23.92 / 28.50 | 12.33 |
| new | 19.78 / 26.85 | 6.02 / 9.86 | 6.45 | 25.65 / 29.03 | 11.72 |

Under this load all three binaries are slower than in the quiet runs above, and they are
the same within noise. The reparse fix is not visible in the driver's input numbers at
this load, so its own measurements are in ide-index's report. The GUI does not yet call
`refresh_symbols()` per keystroke, which `crates/ide-index/README.md` lists as optional;
that is left for later.

## UI-thread work added by the lane

None of the lane's work does I/O on the UI thread:

- **Trust:** store mutations run on the background executor. Lookups are a canonicalize.
- **Project probe:** runs on its own thread. Detecting the provisional model takes 0.5 ms.
- **ide-fs:** the walk runs on its own thread, the quick-open list is built on the
  background executor, and disk checks (`stat`, read, hash) and reloads are off-thread.
- **Pickers:** matching is O(candidates) with no allocations per keystroke.
- **Project search:** the search and the replace plan run on their own thread or the
  background executor. Disk writes for closed files are off-thread too. The UI thread turns
  each batch into rows, which is O(lines in the batch).
