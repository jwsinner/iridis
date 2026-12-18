# C-14 toolchain doctor and installer: performance

Measured 2026-12-18 on the shared Linux machine (16 cores, Ubuntu 24.04, glibc 2.39; load
average 16–31 from other lanes). Decisions: ADRs 0380–0387.

## Detection: off the UI thread, ~0.3 ms, no process

`cargo run --release -p ide-toolchain --example detect -- <project> 200`, a restricted
project (files only), host release build. "resolve" is ADR 0051 resolution with the
`~/.elixir-install` fallback (what the IDE runs for every project); "report" is the
doctor's model (version files, installs, platform; only while the doctor is open).

| Case | resolve first | resolve p50 / p95 | report p50 / p95 | processes |
|---|---:|---:|---:|---:|
| nothing installed, bare `PATH` | 0.333 ms | 0.117 / 0.134 ms | 0.108 / 0.123 ms | 0 |
| Elixir 1.20.5 / OTP 29.2 on `PATH` | 0.403 ms | 0.289 / 0.321 ms | 0.120 / 0.134 ms | 0 |
| fallback to an installed pair | 0.499 ms | 0.366 / 0.391 ms | 0.173 / 0.186 ms | 0 |

What C-14 adds to the open path when a toolchain is found: two environment lookups
(`Layout::from_env`) and one `is_usable` check, on the background pipeline. The
`toolchain.detect` budget proposed in ADR 0384 (p95 ≤ 5 ms on `library`) covers the sum.

A trusted resolution still runs the version probe (one `elixir` start): 193–536 ms through
the fallback in the gated test, the same cost as before C-14 for any trusted project.

## Startup: `ttw.s1` unchanged

Release builds of main (9abb873) and this branch (main merged), Docker
`iridis-linux-run:spike`, Xvfb `-noreset`, library fixture, trusted for perf, a fresh data
directory and project copy per launch.

**Paired launches (the measurement to trust on a loaded machine).** One container,
alternating main/new launches (order flipped every pair), each straight to
`editor.file_visible` (= `ttw.s1`) with the same environment perf-e2e uses, 40 pairs per
renderer, one warm-up each:

| Renderer | main p50 | new p50 | main p25 | new p25 | paired diff new − main (median) | new slower |
|---|---:|---:|---:|---:|---:|---:|
| Intel UHD (ANV, `MESA_VK_WSI_DEBUG=sw`, warm shader cache) | 74.07 ms | 70.31 ms | 60.83 | 66.11 | +0.29 ms | 22 / 40 |
| llvmpipe (software) | 108.63 ms | 104.62 ms | 96.17 | 98.93 | −2.18 ms | 15 / 40 |

The phases before the first frame (`process.start`, `toolchain.resolve.start`,
`ui.app_init`, `ui.window_opened`, `workspace.walked`) differ by under 0.5 ms at p50.

**perf-e2e rounds** (`--scenario launch-empty,ttw-library-cold --runs 5`, interleaved,
p50 ms). Load average 12–45 during these, and whole rounds jump together (p50 and p95
both), so they only bound the effect:

| Renderer | Metric | main rounds | new rounds |
|---|---|---|---|
| llvmpipe | `launch.cold` | 202.6, 76.9, 162.8 | 233.4, 77.4, 190.5 |
| llvmpipe | `ttw.s1.cold` | 261.0, 90.7, 251.3 | 91.0, 196.0, 177.3 |
| Intel, warm cache | `launch.cold` | 100.9, 40.6, 128.7, 47.6, 42.9, 104.2, 51.0 | 48.5, 41.0, 41.4, 109.3, 45.7, 80.6, 113.8 |
| Intel, warm cache | `ttw.s1.cold` | 130.3, 46.9, 50.8, 49.1, 150.9, 165.3, 51.5 | 56.1, 129.9, 122.3, 66.6, 55.9, 155.0, 49.9 |

Quiet rounds agree with the paired launches: llvmpipe 90.7 (main) and 91.0 (new); Intel
46.9–51.5 (main) and 49.9–56.1 (new), within the 6 ms round-to-round spread the same
binary shows (docs/perf/e-gui.md). Why nothing changes: the open path does not wait for
the toolchain (it resolves on the prefetch thread), and when a toolchain is found C-14
adds two environment lookups there.

## Install (real network, gated test)

`IRIDIS_NET_TESTS=1 cargo test -p ide-toolchain --test net -- --nocapture`: scratch HOME,
`PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin`, no Elixir anywhere,
library fixture copied in. Default pair Elixir 1.20.5 (otp-29 zip) on OTP 29.2
(ubuntu-24.04 amd64 build), both pinned. 85,248,174 bytes downloaded.

| Step | Ubuntu 24.04 host (5 runs) | Debian 13 container (1 run) |
|---|---:|---:|
| download OTP (73 MB) | 1.79–2.25 s (one run 15.4 s: network) | – |
| extract OTP | 0.54–0.94 s | – |
| configure OTP (`Install -cross`) | 24–83 ms | – |
| download Elixir (8 MB) | 0.55–1.03 s | – |
| extract Elixir | 0.13–0.23 s | – |
| commit (2 renames) | 0.1 ms | – |
| check (`erl` + crypto, `elixir`) | 0.34–0.90 s | – |
| Hex + Rebar (`mix local.hex`, `local.rebar`) | 1.58–3.00 s | 3.1 s |
| **total** | **5.1–8.3 s** (19.2 s with the slow download) | **8.1 s** |
| then: trusted resolve through the fallback (probe included) | 193–536 ms | 436 ms |
| then: `mix test` on library | 0.59–1.2 s, 22 passed | 1.7 s, 22 passed |

In the GUI (debug build under Xvfb, same network): 6.1 s from Download and Install to the
doctor showing the new toolchain, Hex included; the project's services were reopened and
the status bar showed "Elixir 1.20.5 · OTP 29.2" 1 ms later.

The doctor's progress reaches the UI at most ~20 times a second; the install thread does
the hashing (SHA-256 while streaming) and extraction.

## Reproduce
```sh
# paired launches (in iridis-linux-run:spike with the toolchain on PATH; software: lvp_icd.json
# and no MESA_VK_WSI_DEBUG); read the first `editor.file_visible` ts from each /tmp/t.json
export DISPLAY=:91 IRIDIS_TRUST_FOR_PERF=1 IRIDIS_TRACE_EXIT_AFTER=editor.file_visible \
  MESA_SHADER_CACHE_DIR=/tmp/msc VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/intel_icd.json \
  MESA_VK_WSI_DEBUG=sw
Xvfb :91 -noreset -nolisten tcp & sleep 1
run() { rm -rf /tmp/p /tmp/d; cp -r fixtures/library /tmp/p
  (cd /tmp/p && IRIDIS_DATA_DIR=/tmp/d IRIDIS_TRACE=/tmp/t.json \
     IRIDIS_TRACE_LAUNCH_UNIX_NS=$(date +%s%N) "$1" /tmp/p /tmp/p/lib/sample_bank/account.ex); }
for i in $(seq 40); do run ./iridis-main; run ./iridis-new; done   # flip the order every pair
cargo xtask perf-e2e --exe <iridis> --scenario launch-empty,ttw-library-cold --runs 5 \
  [--gpu intel --shader-cache warm]
cargo run --release -p ide-toolchain --example detect -- fixtures/library 200
IRIDIS_NET_TESTS=1 cargo test -p ide-toolchain --test net -- --nocapture --test-threads 1
# keep the scratch HOME for inspection: IRIDIS_NET_TESTS_KEEP=/some/dir
```
