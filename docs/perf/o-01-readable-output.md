# O-01 — Readable output: log.flood and the console's append cost

Ticket O-01. Proposed budgets: `log.flood.frame` (p95 ≤ 8 ms) and `log.flood.latency`
(p95 ≤ 100 ms), on the proposed generated fixture `log-flood-50k`. Also: the console's
append cost must not change. Crates: `ide-output` (the recogniser and rows), `ide-ui`
(`readable/`, the console, the driver).

Decisions:
- [ADR 0800](../adr/0800-uniform-rows.md): flat uniform rows with tail-incremental layout;
- [ADR 0801](../adr/0801-feed-threads.md): recognition on feed threads, with the reader
  threads unchanged;
- [ADR 0808](../adr/0808-log-flood-budget.md): the metrics, the driver and the proposed
  TOML;
- [ADR 0809](../adr/0809-console-append-cost.md): how the append cost is compared.

> Agent measurements, informational (tickets §3.5). Machine: i7-11850H (8C/16T), 32 GiB,
> Ubuntu 24.04, Linux 6.8. Docker `iridis-linux-run:spike` under Xvfb 1440×900×24,
> lavapipe, release build of `iridis`. The host is shared with other lanes; each run's
> 1-minute load average is in the raw results. It was 3.4 to 6.4 during the final series.

## How to run

```sh
cargo build --release -p ide-ui --bin iridis
# 50,000 lines: the committed flood sample, repeated (the proposed fixture, ADR 0808)
IRIDIS_PERF_LOG_FLOOD=crates/ide-output/tests/corpus/elixir-1.20.5/log_flood_sample.log \
IRIDIS_PERF_LOG_FLOOD_LINES=50000 IRIDIS_PERF_LOG_FLOOD_OUT=/tmp/flood.json \
  target/release/iridis fixtures/library
# The same bytes as a file (the runs below used it; sha256 d73541e7…fafb28):
#   for i in $(seq 25); do cat <sample>; done | head -n 50000 > /tmp/flood-50k.log
# Raw path (the console before O-01), for the A/B:   IRIDIS_PERF_LOG_FLOOD_RAW=1
# Paced instead of full speed (lines per second):     IRIDIS_PERF_LOG_FLOOD_RATE=20000
```

The driver starts once the first file is visible:
1. It opens a readable view in the editor area. The view is fed the way the run console
   is: a `LogBuf`, which a thread appends to in 4 KiB chunks as a pipe reader does, and
   which wakes the UI. The UI kicks the feed thread, which recognises the new complete
   lines and pushes them into the model.
2. After 800 ms the thread appends the file, at full speed or at the given rate.
3. When every line is shown, the app writes one `perf: log.flood …` line and the JSON,
   then quits.

The driver measures:
- **frame work:** the view's own work in each frame. That is `ReadableView::render`
  plus the rows it builds (the list's processor), in wall time. It includes any wait for
  the model's lock.
- **line latency:** for each chunk, the time from its append to the start of the first
  frame that shows its last line. In Readable the line must be recognised and in the
  rows; in Raw it must be in the buffer.
- **append:** the appending thread's cost per chunk, which is the lock wait plus
  `LogBuf::push`. O-01 must leave it unchanged.

## The recogniser alone

`cargo bench -p ide-output --bench flood` feeds the 50,000 lines through `Output` and
`Rows`, in 256-line batches:

| Round | Time | Per line | Entries | Rows |
|---|---|---|---|---|
| 0 | 32.6 ms | 0.65 µs | 49,631 | 1,803 |
| 1 | 32.4 ms | 0.65 µs | 49,631 | 1,803 |
| 2 | 28.8 ms | 0.58 µs | 49,631 | 1,803 |
| 3 | 26.8 ms | 0.54 µs | 49,631 | 1,803 |
| 4 | 28.5 ms | 0.57 µs | 49,631 | 1,803 |

The flood is one repeated request log, so identical entries collapse: 49,631 entries
become 1,803 rows.

## Final numbers

There were five full-speed pairs and three paced pairs (20,000 lines/s), alternating
Readable and Raw on the same binary. "Pooled" counts every frame of every run of that
kind.

### Full speed (50,000 lines appended in 13–19 ms; 8 frames a run)

| | Readable | Raw |
|---|---|---|
| Frame work, pooled p50 | 0.35 ms | 0.12 ms |
| Frame work, pooled p95 | 4.03 ms | 3.41 ms |
| Frame work, max | 4.77 ms | 3.63 ms |
| Line latency p95 (worst run) | 60.2 ms | 48.0 ms |
| Line latency p50 (range) | 46.7–54.1 ms | 6.5–7.7 ms |
| Append per 4 KiB chunk, p50 (median of runs) | 12.9 µs | 12.6 µs |
| Append total for 951 chunks (median of runs) | 17.1 ms | 16.5 ms |
| All lines shown | yes, every run | yes, every run |

The worst frame is the first frame of the burst, in both modes: 0.9–4.8 ms in Readable
and 0.06–3.6 ms in Raw. It is shaping the first full screen of text. Raw has lower latency
because the lines need no recognition. Readable shows all 50,000 lines about 50 ms after
the first append, about the recogniser's cost for 50,000 lines plus a frame.

### Paced, 20,000 lines/s (2.5 s; 53 frames a run)

| | Readable | Raw |
|---|---|---|
| Frame work, pooled p50 | 0.46 ms | 0.12 ms |
| Frame work, pooled p95 | 0.52 ms | 0.21 ms |
| Frame work, max | 1.11 ms | 0.28 ms |
| Line latency p95 (worst run) | 46.6 ms | 45.6 ms |
| Append per chunk, p50 (median of runs) | 51.6 µs | 53.6 µs |
| Append total (median of runs) | 48.2 ms | 50.3 ms |

Paced, the latency in both modes is set by the console's existing wake-up cadence (a
frame about every 48 ms), not by recognition. A paced chunk costs more than a full-speed
one (52 against 13 µs) in both modes, because the thread sleeps between chunks and wakes
cold.

### Against the proposed budgets

| Metric | Budget | Measured (worst p95) | |
|---|---|---|---|
| `log.flood.frame` | p95 ≤ 8 ms | 4.03 ms pooled; 4.77 ms worst single run (p95 = max at 8 frames) | holds |
| `log.flood.latency` | p95 ≤ 100 ms | 60.2 ms | holds |
| Console append cost | no regression | 12.9 against 12.6 µs per chunk at full speed, 51.6 against 53.6 µs paced | unchanged (within run-to-run spread) |

## What changed during the work

The first series used feed batches of 2,048 lines per hold of the model's lock. During
a full-speed burst the view's first two frames waited for the lock:

| Batch | Readable frames, per run (ms) |
|---|---|
| 2,048 | 6.85, 1.79, 0.31, … · 7.69, 5.03, 0.35, … · 5.57, 6.28, 0.32, … |
| 256 | 0.81, 0.16, 0.17, … · 3.77, 0.16, 0.18, … · 2.23, 0.18, 0.18, … |

One 2,048 run reached 8.44 ms, above the budget. With 256-line batches the worst frame
is the cold first frame that Raw also has, and the steady frames dropped from about
0.33 to 0.17 ms. Line latency did not change (p95 50–60 ms both ways). ADR 0801 records
the batch size.

## Append-cost method and its limit

The ticket asks for the console's append cost to be unchanged, in paired runs. The reader
threads' code is unchanged: `LogBuf::push` is byte for byte the code on main. The only
new work on that path is the feed thread taking the same lock to copy complete lines. The
A/B runs one binary in two modes: Raw, which has no feed thread and is the console's draw
path before O-01, against Readable. They alternate on the same machine. A build of main
was not run in the driver, because main has no `log.flood` driver (ADR 0809).

## Raw results

`perf: log.flood` lines of the final series, with the load average before and after
each run:

```
load 6.43 -> 5.92 | mode=readable rate=full frames=8 frame_work_ms p50=0.49 p95=4.35 max=4.35 latency_ms p50=50.0 p95=56.1 max=58.5 append_us_per_chunk p50=12.8 p95=52.0 append_total_ms=17.1
load 5.92 -> 5.92 | mode=raw      rate=full frames=8 frame_work_ms p50=0.12 p95=3.41 max=3.41 latency_ms p50=6.5 p95=47.6 max=48.2 append_us_per_chunk p50=12.6 p95=45.5 append_total_ms=16.5
load 5.92 -> 5.52 | mode=readable rate=full frames=8 frame_work_ms p50=0.49 p95=4.77 max=4.77 latency_ms p50=46.7 p95=53.1 max=53.8 append_us_per_chunk p50=12.9 p95=51.3 append_total_ms=17.4
load 5.52 -> 5.08 | mode=raw      rate=full frames=8 frame_work_ms p50=0.13 p95=3.13 max=3.13 latency_ms p50=6.5 p95=48.0 max=48.6 append_us_per_chunk p50=12.4 p95=52.2 append_total_ms=16.5
load 5.08 -> 5.08 | mode=readable rate=full frames=8 frame_work_ms p50=0.17 p95=4.03 max=4.03 latency_ms p50=48.9 p95=55.3 max=55.9 append_us_per_chunk p50=13.0 p95=46.4 append_total_ms=16.8
load 5.08 -> 6.12 | mode=raw      rate=full frames=8 frame_work_ms p50=0.10 p95=3.63 max=3.63 latency_ms p50=6.7 p95=47.5 max=48.1 append_us_per_chunk p50=12.9 p95=41.9 append_total_ms=16.8
load 6.12 -> 6.12 | mode=readable rate=full frames=8 frame_work_ms p50=0.16 p95=0.94 max=0.94 latency_ms p50=54.1 p95=60.2 max=60.9 append_us_per_chunk p50=12.8 p95=15.9 append_total_ms=13.0
load 6.12 -> 5.87 | mode=raw      rate=full frames=8 frame_work_ms p50=0.04 p95=0.06 max=0.06 latency_ms p50=7.7 p95=13.8 max=14.5 append_us_per_chunk p50=12.3 p95=15.4 append_total_ms=12.4
load 5.87 -> 5.64 | mode=readable rate=full frames=8 frame_work_ms p50=0.21 p95=3.79 max=3.79 latency_ms p50=48.7 p95=54.9 max=56.7 append_us_per_chunk p50=13.0 p95=47.7 append_total_ms=18.0
load 5.64 -> 5.64 | mode=raw      rate=full frames=8 frame_work_ms p50=0.12 p95=3.62 max=3.62 latency_ms p50=7.1 p95=47.2 max=47.9 append_us_per_chunk p50=13.4 p95=47.3 append_total_ms=16.9
load 5.64 -> 5.34 | mode=readable rate=20000 frames=53 frame_work_ms p50=0.45 p95=0.51 max=1.11 latency_ms p50=24.9 p95=46.6 max=48.9 append_us_per_chunk p50=51.6 p95=68.9 append_total_ms=48.2
load 5.34 -> 4.92 | mode=raw      rate=20000 frames=53 frame_work_ms p50=0.13 p95=0.17 max=0.21 latency_ms p50=23.8 p95=45.6 max=48.0 append_us_per_chunk p50=52.8 p95=73.9 append_total_ms=47.8
load 4.92 -> 4.52 | mode=readable rate=20000 frames=53 frame_work_ms p50=0.44 p95=0.53 max=0.59 latency_ms p50=24.7 p95=46.3 max=48.8 append_us_per_chunk p50=49.2 p95=67.5 append_total_ms=44.3
load 4.52 -> 4.05 | mode=raw      rate=20000 frames=53 frame_work_ms p50=0.12 p95=0.21 max=0.28 latency_ms p50=23.9 p95=45.6 max=48.5 append_us_per_chunk p50=56.3 p95=79.3 append_total_ms=53.3
load 4.05 -> 3.72 | mode=readable rate=20000 frames=53 frame_work_ms p50=0.46 p95=0.50 max=0.56 latency_ms p50=24.9 p95=46.5 max=49.0 append_us_per_chunk p50=53.4 p95=76.3 append_total_ms=52.6
load 3.72 -> 3.43 | mode=raw      rate=20000 frames=53 frame_work_ms p50=0.13 p95=0.21 max=0.27 latency_ms p50=23.8 p95=45.6 max=48.1 append_us_per_chunk p50=53.6 p95=80.8 append_total_ms=50.3
```

Every run had `lines=50000`, `chunks=951` and `all_shown=true`.
