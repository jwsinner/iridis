# C-06 terminal, IEx and run configurations: performance

Measured 2026-12-18 on the shared Linux machine (16 cores, Ubuntu 24.04; load average
4–33 from other lanes, noted per measurement). Decisions: ADRs 0410–0416.

## Emulator core (headless)

`cargo run --release -p ide-term --example throughput`: 30 MB per workload, 50×200 screen,
median of 5 interleaved rounds, load ~6.

| Workload | alacritty_terminal MB/s | vt100 MB/s | alacritty feed + snapshot per frame, MB/s |
|---|---:|---:|---:|
| plain text | 106.9 | 52.0 | 101.1 |
| SGR colour | 124.9 | 69.6 | 121.9 |
| UTF-8 mixed | 129.1 | 53.6 | 108.8 |
| htop capture (cursor addressing) | 92.2 | 107.4 | 88.3 |

Snapshot (`Emu::snapshot` into a reused `Frame`, 50×200): 47.6 µs after a scroll (every
row rebuilt), 1.00 µs with one damaged row, 0.99 µs with nothing changed. The frame's
buffers are ~28 KiB and reused; nothing is allocated per frame for unchanged rows.

## Through the GUI: a 50 MB flood

`IRIDIS_PERF_TERMINAL=<file>` (ADR 0412's driver): the release app opens the library
fixture (trusted for perf), opens a TERMINAL tab, runs `exec cat <file>` in bash and, when
the PTY closes, logs the bytes per second, the view's frame totals and how late a 10 ms
timer woke on the UI thread meanwhile (the time a keystroke would wait). The file is 50 MB
of generated lines: one in five with SGR colour, one in five with UTF-8 (accents, CJK) and
a bold red error, the rest plain. Window 1360×860 under Xvfb, the default bottom panel
(9 rows × ~170 columns). 5 runs per renderer, load ~17.

| Renderer | MB/s | frames | rows shaped | prepaint mean / max | frame gap p50 / max | UI timer late p95 / p99 / max |
|---|---:|---:|---:|---:|---:|---:|
| llvmpipe | 42.9–49.2 | 19–24 | 150–180 | 0.48–0.57 / 0.85–2.0 ms | 48 / 64–209 ms | 3.6–7.2 / 8.6–20.4 / 8.9–20.4 ms |
| Intel UHD (ANV, `MESA_VK_WSI_DEBUG=sw`) | 49.4–51.6 | 18–21 | 144–163 | 0.40–0.62 / 0.67–2.6 ms | 48 / 80–176 ms | 10.6–18.7 / 18.4–23.6 / 18.4–23.6 ms |

- **The UI stays responsive.** The UI thread is at most ~24 ms late during the flood; the
  terminal's own work per frame (snapshot + shaping of the ~8 rows that changed) is about
  0.5 ms. The fair lock hands the screen to the UI between the reader's 16 KiB slices.
- **Frames come at Xvfb's pace** (48 ms, ADR 0392), one per wake at most (bounded(1)
  channel). The longest gaps (64–209 ms) are the software raster and present under load;
  the UI thread was not late in them (the timer column).
- **Throughput** through the GUI is about half the headless parse rate: the reader thread,
  `cat`, the kernel PTY and the UI share the loaded machine. It is not the UI's bound: the
  UI thread is idle most of the flood.
- **Bounded output:** the 50 MB (about 700,000 lines) leave 10,000 lines of history; the
  badge says "older output dropped" at the top (`docs/demo/img/terminal-scrollback-dropped.png`).

## Startup and typing: unchanged

Release builds of main (e2445f2) and this branch (main merged). Paired launches in one
container, order flipped every pair, library fixture, fresh data directory per launch,
straight to `editor.file_visible` (= `ttw.s1`; `ui.first_frame` is the same frame in this
scenario, as in `docs/perf/c-14-toolchain.md`). Medians and the paired difference:

| Renderer | Round (load) | main p50 | new p50 | paired new − main (median) | new slower |
|---|---|---:|---:|---:|---:|
| llvmpipe | 1 (12) | 94.9 ms | 97.0 ms | +1.72 ms | 19 / 30 |
| llvmpipe | 4 (15) | 96.1 ms | 96.3 ms | +0.34 ms | 21 / 40 |
| llvmpipe | 5 (7) | 97.2 ms | 97.1 ms | +0.19 ms | 21 / 40 |
| Intel, warm cache | 1 (10) | 54.6 ms | 54.9 ms | +0.37 ms | 17 / 30 |
| Intel, warm cache | 2 (15) | 60.7 ms | 61.7 ms | +1.91 ms | 22 / 40 |
| Intel, warm cache | 3 (5) | 54.6 ms | 54.5 ms | −0.82 ms | 18 / 40 |

Rounds 2 and 3 on llvmpipe ran at load 20–33 (p50 235–354 ms for both binaries) and are
left out. The quiet rounds agree: no difference beyond the ~2 ms round-to-round spread.
What C-06 adds before the first frame: two entities (the TERMINAL panel and its state)
and, off the UI thread, the link roots (one `read_dir` of `apps/`, two `canonicalize`).

`edit.input` (`IRIDIS_PERF_EDIT`, 10k-line file, 200 keystrokes, median over runs of each
run's p95):

| Renderer | runs | main work p95 | new work p95 | main painted p95 | new painted p95 | lost |
|---|---:|---:|---:|---:|---:|---:|
| llvmpipe | 4 + 4 | 5.83 ms (0.35 frames) | 5.81 ms (0.35 frames) | 13.50 ms | 13.18 ms | 0 |
| Intel | 6 + 6 | 5.91 ms (0.35 frames) | 5.87 ms (0.35 frames) | 18.71 ms | 19.41 ms | 0 |

(A first Intel set of 4 + 4 gave 3.95 vs 5.12 ms with per-run values 3.4–5.9 and 3.1–6.9:
the same spread; the 6 + 6 set above replaces it.)

## Budget

Proposed in ADR 0416 (exact TOML): `terminal.flood.ui_lateness` p99 ≤ 33 ms on `library`,
and `ide-term` in `perf/hot-crates.toml`.

## Reproduce

```sh
cargo run --release -p ide-term --example throughput
# GUI flood (iridis-linux-run:spike, Xvfb; Intel: --device /dev/dri, VK_ICD_FILENAMES=intel_icd.json,
# MESA_VK_WSI_DEBUG=sw); the result is in the data directory's log:
IRIDIS_TRUST_FOR_PERF=1 IRIDIS_DATA_DIR=/tmp/d IRIDIS_PERF_TERMINAL=/path/to/flood.txt \
  target/release/iridis /tmp/library-copy
grep "perf: terminal.cat" /tmp/d/logs/*
# startup pairs and edit.input: as in docs/perf/c-14-toolchain.md and docs/perf/p-06-caches.md
```
