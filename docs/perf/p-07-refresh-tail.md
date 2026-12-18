# P-07 — Runtime refresh tail on the software renderer

Ticket P-07 · Budgets: `runtime.refresh.full` (p95 ≤ 25 ms), `runtime.refresh.incremental`
(p95 ≤ 10 ms), scenario `runtime-otp-lab-10k` · Crates: `ide-ui`, `ide-runtime`, `ide-perf`,
helper · Decisions:
- [ADR 0390](../adr/0390-runtime-refresh-tail-and-quiet-redraws.md): where the tail came from; quiet redraws; the apply as a pointer swap;
- [ADR 0391](../adr/0391-refresh-span-breakdown-instrumentation.md): the instrumentation, plus the proposed `perf/e2e.toml` metrics;
- [ADR 0392](../adr/0392-gpui-main-thread-hand-off.md): how GPUI 0.3.0 hands a result to the UI thread on each platform, and GPUI's share of a software frame;
- [ADR 0393](../adr/0393-other-off-thread-results.md): git status, the workspace index, test results;
- [ADR 0394](../adr/0394-processes-rows-in-parallel-and-by-iterator.md): PROCESSES by the process iterator, rows read in parallel;
- [ADR 0395](../adr/0395-supervisor-stamps-ignore-our-own-reads.md): incremental trees ignore the helper's own reads.

> Agent measurements, informational (tickets §3.5). Machine: i7-11850H (8C/16T), 32 GiB,
> Ubuntu 24.04, Linux 6.8. Docker `iridis-linux-run:spike` under Xvfb 1440×900×24, Mesa
> 25.2.8, release builds, Elixir 1.20.5 / OTP 29.2, `fixtures/otp` with
> `OTP_LAB_WORKERS=10000`. **software** = lavapipe (`llvmpipe (LLVM 20.1.2, 256 bits)`);
> **Intel** = Mesa ANV on the UHD iGPU, presenting through `MESA_VK_WSI_DEBUG=sw` (ADR 0331).
> The host is shared with two other lanes. Each round's load average (1 min, before → after)
> is given, and it was 14–30 during the acceptance rounds. Main and P-07 runs are
> interleaved.

## Where the tail came from

Method (ADR 0391): with `IRIDIS_PERF_DIAG=1` and `GPUI_MEASUREMENTS=1`, every refresh part
logs when it was queued, ran, finished on its worker (with the VM's answer time and the
decode), reached the UI thread and was applied. Every frame logs its `render`, its last
paint and GPUI's frame duration. The harness's pipe reader stamps each line.

**Before** (main + diagnostics, llvmpipe, 4 rounds × 11 runs; Intel, 1 round). The worker
row comes from the first build that logged VM times, which already had ADR 0390's GUI
changes but not the helper's (11 runs, load 13):

| Part of the span | full | incremental |
|---|---|---|
| Worker: VM answers + decode | tree 6.4 ms (12 answers), processes 10.8 ms (VM 9.2 + decode 1.2) | tree 1.0–5.7 ms (p50 1.85, p90 5.5: only 1 of 11 supervisors "unchanged"), processes delta 3.8 ms |
| Hand-off (worker done → UI thread has it), no frame in flight | 0.01–0.10 ms | 0.01–0.10 ms |
| Hand-off when a frame was in flight | **12 of 44 spans, 2.0–7.1 ms** (Intel: 6 of 11, 3.5–15.4 ms) | 0 of 44 |
| Apply (two `Arc` moves) | ≤ 0.04 ms | ≤ 0.04 ms |

Every frame in flight during a span was ours: the "Waiting for :otp_lab" redraw that the
runtime service requested right before `Ready` started the full refresh. Frames started
inside 30 of 88 spans. So the full refresh's tail was partly the UI thread (that frame's
raster and present), and the incremental tail was the worker waiting for the VM, which
grew with the machine's load (p95 17–29 ms at load 30–39).

**After** (this branch, `IRIDIS_PERF_DIAG`; llvmpipe 2 rounds × 11 runs at load 11–20,
Intel 2 rounds at load 13–32), medians with p90:

| Part | full, llvmpipe | incremental, llvmpipe | full, Intel | incremental, Intel |
|---|---|---|---|---|
| tree worker done | 7.5 (9.0) ms, VM 7.0 | **0.95 (1.9) ms, VM 0.74** | 17.4 (35.4), VM 16.3 | 2.5 (12.7), VM 2.3 |
| processes worker done | 8.7 (10.1) ms, VM 7.0, decode 1.5 | 3.8 (4.4) ms, VM 3.3 | 19.1 (32.5), VM 15.6 | 5.8 (10.9), VM 5.3 |
| hand-off | 0.02–0.03 ms | 0.01–0.02 ms | 0.04–0.05 ms | 0.03–0.04 ms |
| spans with a frame started inside | 0 of 44 | 0 of 44 | 0 of 44 | 0 of 44 |

The Intel diag rounds ran at higher load, which is why their VM times are larger. In
those rounds, 4 of 22 full spans still waited 1.4–16.6 ms for the UI thread with no frame
of ours started in the span. The wait began right after a frame ended. It is Intel only (0 of 44
on llvmpipe). We can't attribute it without a profiler. Candidates are the sw WSI's
work on the main thread outside GPUI's frame measure, or the scheduler at load 19–32. It
shows in the acceptance numbers below (Intel `full.handoff` p95 5.5–15.9 ms in 3 of 5 rounds).

The RUNTIME view is cheap to render: its 24 visible tree rows take 0.09 ms; a whole frame's
CPU side is 1.4–1.7 ms median; raster and present on lavapipe are 3.3–4.0 ms median and
up to 32 ms (ADR 0392).

## What changed
1. **Quiet redraws** (ADR 0390): while a refresh is in flight, the runtime service's own
   redraws wait for the refresh's redraw (a new request after 100 ms goes out). The attach
   redraw is deferred behind `Ready`. The workers build the `Arc`s, so the UI thread only
   swaps pointers.
2. **Git status** (ADR 0393): the status bar's branch and count are set with the badges
   and rows, one redraw per update. The workspace index and test results already had one
   step and no redraw before it, so they are unchanged.
3. **PROCESSES** (ADR 0394): the first 2,000 PIDs from `erlang:processes_iterator/0`
   (OTP 28+), rows read by up to four readers. In the VM, full 4.7–10.3 → 3.1–7.4 ms, delta
   1.25–1.35 → 0.64–0.72 ms.
4. **CHILDREN `if_unchanged`** (ADR 0395) ignores the reductions the helper's own reads
   added to a supervisor, so idle supervisors answer "unchanged" after a PROCESSES read.
5. **Instrumentation** (ADR 0391): `.workers` phases, VM times per worker, per-part log
   lines, `IRIDIS_PERF_DIAG`.

## Acceptance: `runtime-otp-lab-10k`, 10 runs + 1 warm-up per cell, 7 interleaved rounds

main = `9abb873` (main with C-07, perf/e2e.toml as is); P-07 = this branch (the scenario
file adds the ADR 0391 metrics). p50 / p95 ms.

| Round | Renderer | Binary | Load | `full` | `incremental` |
|---|---|---|---|---|---|
| 1 | software | main | 14→15 | 12.7 / 29.4 | 5.9 / 11.6 |
| 1 | software | P-07 | 16→22 | 11.9 / 17.9 | 4.5 / 6.5 |
| 1 | Intel | main | 22→25 | 16.4 / 39.3 | 7.9 / 18.3 |
| 1 | Intel | P-07 | 25→21 | 10.2 / 18.1 | 4.4 / 7.7 |
| 2 | software | main | 21→19 | 13.6 / 22.6 | 5.0 / 7.0 |
| 2 | software | P-07 | 19→21 | 9.0 / 11.0 | 4.4 / 4.9 |
| 2 | Intel | main | 21→22 | 18.3 / 30.7 | 5.1 / 8.0 |
| 2 | Intel | P-07 | 22→19 | 8.6 / 23.5 | 3.9 / 6.3 |
| 3 | software | main | 19→20 | 14.3 / 17.0 | 5.5 / 9.3 |
| 3 | software | P-07 | 19→19 | 9.4 / 10.1 | 3.8 / 6.4 |
| 3 | Intel | main | 19→26 | 33.1 / 55.5 | 13.6 / 19.5 |
| 3 | Intel | P-07 | 26→29 | 19.5 / 35.7 | 7.4 / 15.7 |
| 4 | software | main | 29→22 | 12.2 / 28.1 | 4.4 / 8.3 |
| 4 | software | P-07 | 22→19 | 9.7 / 26.4 | 4.1 / 5.5 |
| 4 | Intel | main | 19→16 | 19.0 / 31.8 | 5.5 / 11.0 |
| 4 | Intel | P-07 | 16→14 | 9.1 / 10.2 | 3.9 / 5.5 |
| 5 | software | main | 14→21 | 23.5 / 34.4 | 14.5 / 19.3 |
| 5 | software | P-07 | 21→30 | 17.5 / 29.4 | 6.1 / 12.2 |
| 5 | Intel | main | 30→25 | 12.3 / 28.5 | 4.3 / 6.5 |
| 5 | Intel | P-07 | 25→23 | 9.3 / 10.0 | 3.7 / 4.9 |
| 6 | software | main | 3→3 | 11.6 / 17.4 | 3.9 / 6.8 |
| 6 | software | P-07 | 3→6 | 8.8 / 12.6 | 3.7 / 4.2 |
| 6 | Intel | main | 6→5 | 12.8 / 26.4 | 4.8 / 7.0 |
| 6 | Intel | P-07 | 5→9 | 8.6 / 9.9 | 3.8 / 4.4 |
| 7 | software | main | 9→8 | 11.3 / 19.8 | 5.7 / 9.0 |
| 7 | software | P-07 | 8→7 | 8.8 / 10.7 | 3.8 / 4.0 |
| 7 | Intel | main | 6→8 | 12.3 / 20.1 | 4.5 / 7.3 |
| 7 | Intel | P-07 | 8→12 | 20.7 / 29.0 | 4.5 / 16.1 |

**Medians of the seven rounds** (p50 / p95 ms; rounds within both budgets at p95):

| Renderer | Binary | `full` (≤ 25) | `incremental` (≤ 10) | Rounds within both |
|---|---|---|---|---|
| software | main | 12.7 / 22.6 | 5.5 / 9.0 | 4 of 7 |
| software | P-07 | 9.4 / **12.6** | 4.1 / **5.5** | 5 of 7 |
| Intel | main | 16.4 / **30.7** | 5.1 / 8.0 | 1 of 7 |
| Intel | P-07 | 9.3 / **18.1** | 3.9 / **6.3** | 5 of 7 |

Both budgets are met at p95 on both renderers in the median round. The P-07 cells that miss
are software rounds 4 and 5 (load 19–30) and Intel rounds 3 and 7. In round 7, runs 5–10
of the P-07 cell doubled their worker time while the load rose from 8 to 12: another
lane's build started. In every missing cell `full.worker` p95 is 20–29 ms: the VM shares
the cores with the other lanes. A
single cell of 10 runs puts its worst run at p95. ADR 0346's starting point on llvmpipe was
26.5 / 24.1 ms p95.

ADR 0391's split, P-07, medians of rounds 1–5, p50 / p95: software `full.worker`
9.7 / 16.5, `full.handoff` 0.0 / 0.1, `incremental.worker` 4.4 / 6.3,
`incremental.handoff` 0.0 / 0.1. Intel: `full.worker` 9.3 / 10.2, `full.handoff`
0.0 / 5.5, `incremental.worker` 3.9 / 6.3, `incremental.handoff` 0.0 / 0.1. Over all
55 traces per renderer (warm-ups included), the full span's hand-off took more than 1 ms in 2 on software
(8.0, 13.6 ms) and in 6 on Intel (5.5–15.9 ms). It never did for an incremental span.

### The helper changes, A/B under heavy load (llvmpipe, 2 interleaved rounds, p50 / p95 ms)

| Binary | Round 1 (load 29–39) `full` / `incremental` | Round 2 (load 27–39) |
|---|---|---|
| ADR 0390 only | 20.4 / 24.3 · 10.4 / 29.2 | 31.8 / 44.3 · 8.4 / 17.1 |
| + ADRs 0394, 0395 | 15.8 / 20.4 · 6.5 / 16.0 | 9.5 / 16.1 · 4.4 / 7.5 |
| + 0395 and the iterator, no parallel readers | 20.2 / 23.0 · 7.2 / 14.2 | 13.1 / 16.1 · 3.7 / 6.5 |

## Git status (ADR 0393)
`ttw-library-git` with diagnostics, 2 interleaved rounds × 10 runs, llvmpipe, load 24–47.
Before, 0 of 48 updates had a frame start between the status and its view. After, 1 of 48
did (another view's frame at startup). The view builds in 0.03–1.0 ms on `library`, well
inside the 48 ms frame pacing of Xvfb, so the change has no measurable effect on this
fixture. `ttw.s1.git` p50 117.7 / 148.3 ms before and 227.5 / 101.5 ms after: the load
from other lanes, not the change.

## No regression

**Startup** (`launch-empty`, `ttw-library-cold` with `exit_after` cut at
`index.syntactic_ready` so a run takes ~2 s instead of ~12 s; scenario file otherwise as
`perf/e2e.toml`). 10 runs per cell, interleaved, medians of the rounds' p50 / p95 ms:

| Renderer | Binary | Rounds, load | `launch.cold` | `ttw.s1.cold` | `ttw.s2.cold` |
|---|---|---|---|---|---|
| software | main | 7, 14–27 | 79.0 / 89.2 | 90.8 / 115.0 | 83.8 / 105.0 |
| software | P-07 | 7, 13–25 | 76.4 / 79.5 | 92.1 / 110.8 | 84.5 / 103.7 |
| Intel | main | 5, 13–25 | 41.8 / 48.8 | 52.4 / 65.3 | 45.5 / 56.5 |
| Intel | P-07 | 5, 14–25 | 41.8 / 43.9 | 50.9 / 63.1 | 44.4 / 55.8 |

Single software cells ranged from 86 to 186 ms p50 for `ttw.s1.cold` on either binary. The
differences are within this machine's noise. Nothing on the startup path changed except
one `OnceLock` load per frame for `IRIDIS_PERF_DIAG`.

**Editor** (`IRIDIS_PERF_EDIT`, `IRIDIS_PERF_EDIT_LINES=10000,50000`, llvmpipe under
`xvfb-run`, 6 interleaved rounds, order swapped after the third, load 3–18), medians of p95 ms:

| Binary | 10k `input_work` | 10k `input_handled` | 50k `input_work` | 50k `input_handled` |
|---|---:|---:|---:|---:|
| main | 6.08 | 1.97 | 10.60 | 5.95 |
| P-07 | 6.18 | 2.04 | 10.29 | 5.80 |

No editor code changed.

## Reproduce
```sh
# Release build; the scenario file = perf/e2e.toml plus ADR 0391's metrics.
cargo build --release -p ide-ui
cargo xtask perf-e2e --exe target/release/iridis --scenarios-file e2e-p07.toml \
  --scenario runtime-otp-lab-10k --runs 10            # add --gpu intel --shader-cache warm
# The breakdown: the same with IRIDIS_PERF_DIAG = "1" and GPUI_MEASUREMENTS = "1" in the
# scenario's env. The app's stderr shows the per-part lines and the frame timeline:
#   diag <unix s> runtime.refresh.full.end: processes: queued …, ran …, done … (VM … in N
#   answers, decode …), UI got it …, applied … ms
#   diag <unix s> render / painted ; frame duration: …
# The helper side alone (OTP 27+ on PATH):
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test phase_e -- --ignored
```
