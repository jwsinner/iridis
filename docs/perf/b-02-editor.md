# B-02 — Editor integration: measurements

Ticket B-02 · Budgets: `edit.input` (1 frame p95), `edit.open` (`large-file-10k`, 16 ms
p95), `ttw.s1` · Decisions: ADR 0150–0153

**All numbers are software-rendered**: Linux, Docker `iridis-linux-run:spike`, Xvfb +
llvmpipe (Mesa), release build, on the agent box (i7-11850H) while other agents were
building. Windows/GPU numbers are still to come.

## `ttw.s1` before / after (A-13 finding 1)

`cargo xtask perf-e2e --exe <bin> --scenario ttw-floor,ttw-library-cold,ttw-library-warm
--no-write`, base = main at 997108c, new = this branch; run base, new, base, new
back-to-back (p50 / p95 ms):

| Metric | base run 1 | new run 1 | base run 2 | new run 2 |
|---|---|---|---|---|
| `floor.ttw_s1` | 84.3 / 86.3 | 84.8 / 102.4 | 85.1 / 87.0 | 84.7 / 87.2 |
| `ttw.s1.cold` | 179.7 / 185.8 | **95.2 / 96.0** | 175.8 / 176.4 | **94.3 / 97.1** |
| `ttw.s1.warm` | 180.6 / 183.2 | **96.1 / 96.4** | 181.8 / 188.1 | **96.4 / 96.7** |
| ×floor (cold) | 2.13 | 1.12 | 2.07 | 1.11 |
| `ttw.s2.cold` | 83.9 | 86.2 | 82.9 | 85.3 |

The ~85 ms saved is gpui-component's per-tab highlight-query compile, now done once on a
background thread at startup (ADR 0150). `ttw.s2` is unchanged within noise.

## `edit.open` and `edit.input`

In-app driver (ADR 0153): `IRIDIS_PERF_EDIT=out.json xvfb-run iridis <folder>` with a fresh
`IRIDIS_DATA_DIR`. Files from `ide_index::testgen::large_file`, opened from the OS cache;
200 keystrokes mid-file, one every 30 ms (ms):

| | 10k lines (243 KB) | 50k lines (1.2 MB) | Budget |
|---|---|---|---|
| open → first highlighted paint p50 / p95 | **9.7 / 14.6** | 11.7 / 24.0 | 16 ms p95 (10k) |
| — background read + first-screen parse | 2.4 | 2.7 | |
| — tab insert (editor state) | 0.14 | 0.54 | |
| — first frame's draw | 2.3 | 3.8 | |
| whole-file parse (background, after paint) | 47 | 253 | |
| keystroke → paint end p50 / p95 | 3.0 / **13.6** | 4.2 / **13.5** | 1 frame (16.7) p95 |
| keystroke work (handled + draw) p50 / p95 | 2.4 / 2.7 | 4.1 / 4.8 | |
| keystroke → next frame request p50 / p95 | 17.4 / 27.9 | 17.5 / 27.6 | |

Both budgets are met on this machine. The open total is mostly the wait for the next frame
tick (up to 16.7 ms): the work is ≈ 5 ms. "Paint end" includes the wait for the frame tick
too; the keystroke's own CPU cost is 2–5 ms. "Next frame request" adds presenting and the
next pacer slot: an upper bound, not the user-visible latency.

Before the no-soft-wrap change (ADR 0150) the first draw alone took 30 ms (10k) / 140 ms
(50k): the wrap map measures every line on the first layout.

## Large file (50k lines)

The tab opens highlighted in ~12 ms (first 400 lines parsed); the rest of the file parses in
the background (~250 ms) and then gets highlighting, folds, bracket matching, outline and
breadcrumbs. Typing during that time stays within one frame; an edit during the background
parse makes it restart. Typing after it costs ~4 ms per keystroke (incremental reparse of
1.2 MB; symbols re-extracted on the 150 ms pause, ~15 ms).
