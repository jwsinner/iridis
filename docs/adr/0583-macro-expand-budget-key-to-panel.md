# 0583 — `macro.expand` budget: key to confirmed panel, p95 ≤ 50 ms on the library fixture

**Status:** accepted; the lead applied it to `perf/budgets.toml` at the C-18b merge (2026-12-19), replacing ADR 0505's budget.
**Date:** 2026-12-19 · **Decided by:** the C-18b agent · **Tickets:** C-18b (supersedes ADR 0505's metric)

## Context
ADR 0505 budgeted `pause_to_panel`: from the end of the 200 ms typing pause to the panel.
ADR 0580 removes the pause, so that metric no longer exists. The ticket asks for key →
panel, with a target of p95 ≤ 50 ms on a quiet machine. The founder's reasoning: 500 keys
per minute is one key every 120 ms. A confirmed update in ≤ 50 ms keeps up with any
realistic typist.

## Measurement
The `IRIDIS_PERF_MACRO` driver (`crates/ide-ui/src/macro_ui/driver.rs`), release build,
`iridis-linux-run:spike`, Xvfb at 1680×1000, 41 edits per run (type `-`, then Backspace):
- **`key_to_panel`**: from the last keystroke (`Window::dispatch_keystroke`, the real input
  path) to the end of the paint of the frame that shows the expansion *of the buffer after
  that keystroke*. An answer for an older buffer does not count. The end of the paint is a
  zero-size canvas painted after the output editor, the same marker as `edit.input`'s.
- Split as ADR 0430 splits `edit.open`:
  - `tick_wait`: from the answer in the panel to the next frame's start;
  - `draw`: that frame's draw;
  - `key_to_panel_work`: everything but the tick wait.
- **The frame tick.** Under C-18 the driver's window was capped at GPUI's inactive rate,
  because Xvfb with no window manager never activates it. That gave a 48 ms tick here, and
  ADR 0505's numbers carry two of them. This driver now opts out of the cap, as `edit.input`,
  the save driver and the app driver already do (`main.rs`): someone typing in a macro is
  looking at an active window. `pacer_ms` is then 16.0, a 60 Hz display's tick.
- **Bursts** (`IRIDIS_PERF_MACRO_RATE`): 5 bursts of 20 keys at a fixed rate. Each records
  the lag from its last key to the confirmed frame, the requests sent, the answers applied,
  and requests sent while one was in flight (`superseded`).

## Results (2026-12-19, 16 cores)
`key_to_panel` p50 / p95 / max in ms. Software is llvmpipe; Intel is the iGPU through
Mesa's software WSI, which ticks at 32 ms here.

| Fixture, renderer, load average | key_to_panel | work | tick wait | applied |
|---|---:|---:|---:|---:|
| library `macros.ex:14:32`, software, ~3–6 | 19.0 / **20.5** / 21.1 | 8.6 / 11.1 | 8.4 / 11.3 | 6.4 / 9.0 |
| library, software, ~7 (15 keys/s run) | 19.5 / **21.1** / 21.2 | 9.0 / 11.3 | 9.8 / 11.4 | 6.4 / 8.6 |
| library, software, ~9 (two runs) | 17.9 / **20.8** / 21.3 · 17.7 / **21.0** / 21.9 | 7.2 / 11.5 · 8.5 / 10.7 | | |
| library, software, ~15 | 19.1 / **20.5** / 21.8 | 8.5 / 10.9 | 8.7 / 11.4 | 6.2 / 8.5 |
| library, Intel (32 ms tick), ~9 | 15.2 / **37.9** / 48.8 | 6.1 / 28.7 | 6.2 / 15.1 | 3.6 / 25.4 |
| phoenix `shop_web.ex:21:22`, software, ~6 | 17.8 / **20.3** / 21.7 | 8.1 / 12.1 | 5.3 / 11.2 | 3.6 / 7.3 |
| phoenix, software, ~6 (15 keys/s run) | 19.1 / **20.6** / 24.5 | 8.5 / 11.7 | | |
| phoenix, software, ~9 (four runs) | **21.2**, **21.1**, **20.8**, **21.7** (max 33.1) | 11.3–12.3 | | |
| phoenix, Intel (32 ms tick), ~9 | 10.8 / **36.7** / 37.9 | 5.3 / 23.1 | 6.0 / 14.1 | 3.1 / 21.3 |
| library, software, ~26–28 (heavily loaded) | 21.0 / **44.4** / 69.4 | 20.9 / 37.1 | 3.4 / 13.9 | 9.1 / 28.7 |
| phoenix, software, ~24–26 (heavily loaded) | 16.7 / **42.5** / 48.0 | 12.4 / 31.6 | 3.7 / 14.3 | 6.0 / 25.2 |

The phoenix case edits `controller/0`'s `quote` and expands a real `use ShopWeb, :controller`
from the app: the large output.

Before, same day and machine, `main` (C-18, 48 ms tick, 21 edits): key → panel p95
**308.6 ms** (library) and **308.5 ms** (phoenix). Of that, 200 ms is the pause and ~96 ms is
the two capped frames.

Bursts, 5 × 20 keys per run, on every software run above:
- 8 keys/s: lag p50 15–20 ms, p95 22–41 ms;
- 15 keys/s: lag p50 10–14 ms, p95 20–24 ms;
- in every burst, requests = answers = 20 and `superseded` = 0. Each answer is back before
  the next key, so nothing queues.
- At 60 keys/s, phoenix: lag 6–12 ms, and one burst merged two keys (18 requests).

## Decision
- Budget `macro.expand` as **`key_to_panel` p95 on the `library` fixture, ≤ 50 ms**. That is
  the ticket's target. It is 2.4× today's p95 at low and at moderate load (20.5 ms), and
  well under one key at 500 keys per minute. On a heavily loaded machine (load ~25 on 16
  cores) p95 was 42–44 ms. So the budget holds there too, with little room: run it with the
  load noted, as for every GUI budget.
- Measure on the uncapped window, which gives a 16 ms tick under Xvfb as on a 60 Hz display.
  The tick wait is reported next to the number but stays in it, because it is what the user
  waits for. A regression that brings back a pause, a VM compile per key (~15 ms, as on
  `main`) on top of a slow frame, or a whole-output re-highlight on the UI thread fails it.
- The fixture must be compiled (`mix compile`) first, as for ADR 0505.

Exact replacement for the `macro.expand` entry in `perf/budgets.toml`. It replaces the
comment block above that entry too:

```toml
# Live macro expansion (C-18, C-18b; ADRs 0500-0505, 0580-0584): from a keystroke in a
# macro's quote body (authoring mode) to the end of the paint of the frame that shows the
# expansion of the buffer after that keystroke (confirmed, not an older answer), with no
# typing pause, in a warm scratch VM. Measured by the IRIDIS_PERF_MACRO driver
# (`key_to_panel_ms`; the window is uncapped as for edit.input, a 16 ms tick under Xvfb),
# release build, with the fixture compiled:
#   IRIDIS_TRUST_FOR_PERF=1 IRIDIS_PERF_MACRO=lib/sample_bank/macros.ex:14:32
#   IRIDIS_PERF_MACRO_TYPE=- IRIDIS_PERF_MACRO_EDITS=41 iridis fixtures/library
# 2026-12-19, llvmpipe under Xvfb: p95 20.5 ms at load ~3-6 and at ~15 (phoenix
# shop_web.ex:21:22: 20.3 ms). C-18, with its 200 ms pause: 308.6 ms.
[[budget]]
metric = "macro.expand"
fixture = "library"
percentile = 95
unit = "ms"
threshold = 50.0
```

No echo metric: the echo was not built (ADR 0584).

## Consequences
- ADR 0505's `pause_to_panel` is gone from the driver. `send_to_panel` (from the request's
  send to the confirmed frame) is the nearest number to it, if one is ever wanted.
- The driver's other outputs (`applied`, `tick_wait`, `draw`, `key_to_panel_work`, bursts)
  are for diagnosis, not budgets.

## How to overrule
Change the threshold or the fixture in the TOML above. To budget the work without the tick
wait (ADR 0430's choice for `edit.open`), point the metric at `key_to_panel_work_ms`. Its
p95 is 11–12 ms on software at these loads.
