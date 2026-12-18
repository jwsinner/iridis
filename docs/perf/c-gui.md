# Phase C GUI (git status, badges, CHANGES, change markers, diffs; Hex search and add; session restore): performance

Measured 2026-12-18 on the shared Linux machine (Intel i7-11850H, 16 threads; software
rendering under Xvfb in `iridis-linux-run:spike`), release builds. Other lanes were building
and measuring at the same time: the load average was 15–22, so p50s move by ±30 ms between
rounds. Rounds were interleaved and every table gives each round. **base** is main at
9198ecf (P-03/P-04 merged, no Phase C GUI); **new** is `ticket/c-gui`. Elixir 1.20.5 /
OTP 29.2. Decisions: ADRs 0320–0328.

## Startup (`cargo xtask perf-e2e --exe … --runs 5`, 6 interleaved rounds)

p50 per round in ms. Rounds 1–3 ran the stock perf/e2e.toml, and rounds 4–6 added the
ADR 0328 scenario.

| Metric | base r1–r6 | base median | new r1–r6 | new median |
|---|---|---:|---|---:|
| `launch.cold` (budget 500) | 164.0 102.9 89.1 234.9 91.3 93.2 | 98.1 | 103.5 112.5 93.8 99.2 157.8 90.8 | 101.3 |
| `floor.ttw_s1` | 158.2 105.8 86.0 251.2 84.7 99.2 | 102.5 | 101.4 137.0 101.6 93.8 119.4 87.0 | 101.5 |
| `ttw.s1.cold` | 131.2 140.9 127.5 205.0 116.2 108.5 | 129.3 | 136.3 146.2 128.8 120.3 121.2 118.2 | 125.0 |
| `ttw.s2.cold` | 123.0 133.7 116.8 193.4 109.0 101.4 | 119.9 | 122.3 126.1 121.1 105.9 106.7 102.9 | 113.9 |
| `ttw.s4.cold` | 914 784 737 1731 794 655 | 789 | 836 957 760 709 796 671 | 778 |
| `ttw.s1.warm` (session restore) | 172.8 128.2 112.8 108.4 110.9 121.7 | 117.2 | 163.9 121.3 113.8 113.4 114.3 119.9 | 117.1 |
| `ttw.s2.warm` | 163.9 117.8 104.7 99.0 100.8 102.3 | 103.5 | 151.0 111.6 105.8 104.1 99.4 106.0 | 105.9 |
| `s2f.test.ide` (budget p95 200; r1–r3) | 165.1 166.6 157.9 | 165.1 | 163.3 156.0 167.3 | 163.3 |
| `compile.redundant` (budget 0) | 0 ×6 | 0 | 0 ×6 | 0 |
| `ttw.s1.git` (ADR 0328; r4–r6) | 132.8 123.8 106.4 | 123.8 | 109.0 147.1 147.9 | 147.1 |
| `ttw.s2.git` (r4–r6) | 121.2 111.5 95.9 | 111.5 | 101.5 131.6 136.6 | 131.6 |

No metric moved beyond this machine's noise. `ttw.s1.warm` restores through `SessionStore`
now. It reads one file and parses one more view string per tab, and was 117.2 against
117.1 ms.

The `ttw.s1.git` rounds looked like a regression (new 147 against 124 ms), so I measured
again more directly. I ran 20 alternating launches of each binary on the same fixture with
and without a `.git` (one container per binary, untrusted, exit at `ttw.s2`; trace times
from process start, in ms):

| Binary | Project | `ui.window_opened` p50 | `editor.file_visible` p50 / p95 / min |
|---|---|---:|---|
| base | plain | 101.3 | 115.5 / 178.5 / 92.4 |
| base | git | 107.2 | 117.6 / 182.6 / 97.4 |
| new | plain | 107.2 | 123.0 / 163.4 / 91.9 |
| new | git | 101.8 | **113.5** / 159.1 / 93.8 |

A repository costs the new binary nothing before the file is visible. The r4–r6 git rounds
ran later than the cold ones, while other lanes were busy. Discovery runs on the background
executor. The status service is its own thread and starts after the first tree. In these
runs the first status always arrived after `ttw.s2` (see below).

## Git on open: what happens after the file is visible

Release binary, `RUST_LOG=debug`, fresh app data, untrusted, times from the log:

| Project | Walk done | Repository discovered | First status | Badges and rows built (background) |
|---|---:|---:|---:|---:|
| library fixture as a repository (2 changes) | 197.1 ms | 247.3 ms | 252.5 ms | 0.07 ms |
| `big100k` (100,001 tracked files, 81 changes; c-09-git.md), first run, right after creating it | 300.2 ms | 745.6 ms | 904.6 ms | 1.05 ms (132 badges) |
| `big100k`, second run | 109.1 ms | 142.1 ms | 239.0 ms | 0.73 ms |

On the UI thread each new status costs two `Arc` swaps, one for the Files badges and one for
the CHANGES rows, plus a status-bar label. A Files frame looks up the visible rows only
(`uniform_list`, a hash lookup by `EntryId` each). Nothing per frame depends on the size
of the tree or of the status.

## Editor (`IRIDIS_PERF_EDIT`, ADR 0153)

10k- and 50k-line files from `ide_index::testgen::large_file`. In "git", the files are
committed in a repository (the editor then reads their base, keeps change markers and
re-diffs as you type). In "plain", there is no repository. p95 in ms, median of the rounds
(git: 3 rounds; plain: 6):

| Binary | Project | 10k work | 10k handled | 50k work | 50k handled | 10k / 50k open |
|---|---|---:|---:|---:|---:|---:|
| base | plain | 4.12 | 1.20 | 7.25 | 3.63 | 20.5 / 27.1 |
| new | plain | 4.64 | 1.33 | 8.03 | 4.14 | 21.2 / 23.3 |
| base | git | 4.61 | 1.29 | 7.61 | 4.13 | 22.4 / 27.9 |
| new | git | **4.15** | **1.17** | **6.84** | **3.48** | 23.2 / 25.6 |

Per-round spread: base plain 10k work 3.81–4.54, new plain 4.16–6.35. Every keystroke is
within a quarter to a half of a frame (`edit.input` budget: 1 frame p95). With markers on, the
new binary is no slower than base. Plain new is about 0.5 ms p95 above base in the median
but inside base's own range. Without a repository the marker path returns at its first check.
`edit.open` p95 is over its 16 ms budget for both binaries on this loaded machine (d-gui.md
measured 25–31 ms in the same setup), so this lane did not cause it.

Quick open: no ide-search or picker code changed.

## Hex

- `hex.search` through the GUI (recorded transport, `IRIDIS_HEX_RECORDED`, debug build):
  IDE side 0.47 ms for 14 results (decode, rows, installed status), logged per search
  as `hex.search: … ide X ms, network Y ms`. The budget (p95 ≤ 2 ms) is measured by
  `ide-hex`'s `search_overhead` example. The GUI adds a 250 ms typing debounce before the
  request, which is not counted as overhead.
- Planning an add (`plan_add` plus a whole-file diff of `mix.exs`) runs on the background
  executor. The apply is one editor replace, or one atomic write when `mix.exs` is not open.

## Binary size

Stripped release binary: 58,085,648 → 65,057,360 bytes (+6.97 MB, +12%). Unstripped:
318.7 → 360.0 MB. This includes gix (ide-git) and every new view. ide-hex was already
linked (C-04 hovers).

## Reproduce

```sh
# Startup (the git scenario from a copy of perf/e2e.toml with ADR 0328's text appended,
# mounted over perf/e2e.toml):
cargo xtask perf-e2e --exe target/release/iridis \
  --scenario ttw-floor,launch-empty,ttw-library-cold,ttw-library-git,ttw-library-warm --runs 5
# Git timings after open: fresh IRIDIS_DATA_DIR, RUST_LOG=debug, then
grep -E 'walked|git:' <data dir>/logs/iridis.log
# Editor in a repository: commit large_10000.ex/large_50000.ex under <project>/lib/iridis-perf-edit-<pid>
# (the app is pid 1 when exec'd in a container), then
IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_DIR=<project>/lib iridis <project>
```
