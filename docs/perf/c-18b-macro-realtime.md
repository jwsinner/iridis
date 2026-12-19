# C-18b macro viewer in real time: performance

Measured on 2026-12-19 on the shared Linux machine (16 cores), Elixir 1.20.5 / OTP 29.2.
Load averages are given per run, because other lanes come and go. The fixtures are the
same as C-18's (`docs/perf/c-18-macro-viewer.md`):
- `fixtures/library`, compiled;
- the generated Phoenix 1.8 app `shop`, compiled, outside the repo.

Decisions: ADRs 0580–0584. The budget proposal is ADR 0583. The echo decision is ADR 0584:
not built.

## Key → panel in the app (`IRIDIS_PERF_MACRO`)
Release build, `iridis-linux-run:spike`, Xvfb at 1680×1000. 41 edits per run type `-` and
remove it again, then 5 bursts of 20 keys. `key_to_panel` runs from the key to the end of
the paint of the frame showing the expansion of the buffer after that key; an answer for an
older buffer does not count. The driver's window is uncapped, as for `edit.input` (ADR
0583), so the tick is 16 ms on llvmpipe. Intel runs use the iGPU through Mesa's software
WSI, which ticks at 32 ms.

p50 / p95 / max, ms:

| Run | load | key_to_panel | work (no tick wait) | tick wait | applied |
|---|---:|---:|---:|---:|---:|
| library, llvmpipe, 8 keys/s bursts | 2.5–5.5 | 19.0 / **20.5** / 21.1 | 8.6 / 11.1 / 11.8 | 8.4 / 11.3 | 6.4 / 9.0 |
| library, llvmpipe, 15 keys/s | 7 | 19.5 / **21.1** / 21.2 | 9.0 / 11.3 / 15.5 | 9.8 / 11.4 | 6.4 / 8.6 |
| library, llvmpipe, 15 keys/s (a) | 9 | 17.9 / **20.8** / 21.3 | 7.2 / 11.5 / 18.6 | 2.1 / 11.5 | 5.3 / 9.3 |
| library, llvmpipe, 15 keys/s (b) | 9 | 17.7 / **21.0** / 21.9 | 8.5 / 10.7 / 13.1 | 7.0 / 11.4 | 4.5 / 8.6 |
| library, llvmpipe, 8 keys/s | 15 | 19.1 / **20.5** / 21.8 | 8.5 / 10.9 / 16.2 | 8.7 / 11.4 | 6.2 / 8.5 |
| library, Intel, 8 keys/s | 8–9 | 15.2 / **37.9** / 48.8 | 6.1 / 28.7 / 34.1 | 6.2 / 15.1 | 3.6 / 25.4 |
| phoenix, llvmpipe, 8 keys/s | 5.5–7 | 17.8 / **20.3** / 21.7 | 8.1 / 12.1 / 15.8 | 5.3 / 11.2 | 3.6 / 7.3 |
| phoenix, llvmpipe, 15 keys/s | 6.5–7 | 19.1 / **20.6** / 24.5 | 8.5 / 11.7 / 13.6 | 8.8 / 11.2 | 6.5 / 8.0 |
| phoenix, llvmpipe, 8 keys/s (a) | 10–13 | 19.1 / **21.2** / 21.6 | 8.9 / 12.3 / 12.5 | 9.0 / 10.8 | 6.6 / 9.8 |
| phoenix, llvmpipe, 8 keys/s (b) | 9 | 18.0 / **21.1** / 21.5 | 7.9 / 11.6 / 13.7 | 8.9 / 11.1 | 5.0 / 8.9 |
| phoenix, llvmpipe, 15 keys/s (a) | 9 | 18.4 / **20.8** / 21.6 | 8.0 / 11.3 / 15.0 | 5.1 / 11.2 | 6.1 / 9.4 |
| phoenix, llvmpipe, 15 keys/s (b) | 8–9 | 18.8 / **21.7** / 33.1 | 8.6 / 11.7 / 29.9 | 9.0 / 11.2 | 6.4 / 9.3 |
| phoenix, Intel, 15 keys/s | 8–9 | 10.8 / **36.7** / 37.9 | 5.3 / 23.1 / 26.5 | 6.0 / 14.1 | 3.1 / 21.3 |
| library, llvmpipe, 15 keys/s, after merging main | 26–28 | 21.0 / **44.4** / 69.4 | 20.9 / 37.1 / 60.2 | 3.4 / 13.9 | 9.1 / 28.7 |
| phoenix, llvmpipe, 15 keys/s, after merging main | 24–26 | 16.7 / **42.5** / 48.0 | 12.4 / 31.6 / 46.3 | 3.7 / 14.3 | 6.0 / 25.2 |

- Library is `lib/sample_bank/macros.ex:14:32`, inside `defconst`'s `quote`.
- The last two rows ran while other lanes kept the machine at load ~25 on 16 cores. p95
  doubles there but stays under 50 ms; the bursts still got 20 answers for 20 keys.
- Phoenix is `lib/shop_web.ex:21:22`, inside `controller/0`'s `quote`. It expands a real
  `use ShopWeb, :controller` from the app: the large output.

**Before**, `main` built the same day, same machine, load ~3 (21 edits; C-18's driver with
its capped 48 ms tick):

| Run | key_to_panel p50 / p95 / max | pause_to_panel p95 | applied p50 / p95 |
|---|---:|---:|---:|
| library | 308.2 / **308.6** / 308.6 | 108.6 | 19.7 / 23.2 |
| phoenix | 307.5 / **308.5** / 308.6 | 108.4 | 18.9 / 21.5 |

So the confirmed key → panel p95 went from ~309 ms to ~21 ms:
- the 200 ms pause is gone (ADR 0580);
- the VM step is ~6× cheaper (ADR 0582);
- `applied` (the answer in the panel, the UI's share) went from ~20 to ~6 ms p50 (ADR 0581);
- the capped tick is gone from the measurement (ADR 0583).

### Bursts
Five bursts of 20 keys per run, alternating `-` and Backspace at a fixed rate. Lag runs from
the burst's last key to the frame with the confirmed expansion of the final text.

| Rate | runs | lag p50 (per run) | lag max (per run) | requests / answers / superseded per burst |
|---|---:|---|---|---|
| 8 keys/s | 5 (llvmpipe) + 1 Intel | 15.5–20.1 ms | 21.9–40.7 ms (Intel 43.4) | 20 / 20 / 0, every burst |
| 15 keys/s | 6 (llvmpipe) + 1 Intel | 10.4–14.2 ms | 19.7–23.6 ms (Intel 55.7) | 20 / 20 / 0, every burst |
| 60 keys/s | 1 (phoenix, llvmpipe) | 12.2 ms | 12.3 ms | 20/20/0 in four bursts, 18/18/0 in one (two keys merged) |

Nothing piles up. An answer (~2–3 ms in the VM, ~6 ms to the panel) is back before the
next key even at 15 keys/s. At 60 keys/s the in-flight gate merges keys (ADR 0580). Every
burst ends with the panel showing the final text: the driver checks the confirmed answer
against the buffer's last version.

Reproduce (after `mix compile` in the fixture):
```sh
IRIDIS_TRUST_FOR_PERF=1 IRIDIS_PERF_MACRO=lib/sample_bank/macros.ex:14:32 \
IRIDIS_PERF_MACRO_TYPE=- IRIDIS_PERF_MACRO_EDITS=41 IRIDIS_PERF_MACRO_RATE=15 \
IRIDIS_PERF_MACRO_OUT=/tmp/m.json target/release/iridis fixtures/library
```
`IRIDIS_PERF_MACRO_BURST` and `IRIDIS_PERF_MACRO_BURSTS` change the burst size (default 20)
and count (default 5).

## The VM step: gated test `authoring_latency_breakdown`
`IRIDIS_ELIXIR_TESTS=1 IRIDIS_PHOENIX_FIXTURE=<shop> cargo test -p ide-runtime --test
macro_elixir -- --ignored --nocapture --test-threads=1 authoring_latency`. This is a debug
test build; the VM's share is the same in release. Each case runs 40 edits that alternate
two texts, so every request is a real change (20 for the full compile). Main (the same test
added to a `main` tree) and branch alternate, three rounds each, load average 2.7–2.9.

submit → decoded, p50 / p95 µs, the median of three runs:

| Case | main | branch |
|---|---:|---:|
| library `defconst`, quote-body edit | 14,613 / 16,636 | 2,360 / 2,522 |
| phoenix `controller/0`, quote-body edit | 12,543 / 14,638 | 2,097 / 2,147 |
| phoenix `controller/0`, macro-time edit (full compile) | 12,527 / 14,602 | 6,175 / 6,688 |
| phoenix `use ShopWeb, :controller`, call site | 2,106 / 2,118 | 1,716 / 1,873 |

`main`'s values cluster at multiples of 2 ms: the service's old 2 ms poll. ADR 0582 has the
breakdown by part (module compile 8.3 → 0.15 ms, restore after each request 1.5 ms → only
when needed, channel 4.4 → 0.27 ms).

Correctness: `templates_expand_like_compiled_quotes` (gated) compares template expansions
with plain Elixir's `Macro.expand_once` for `location: :keep`, `unquote_splicing`, nested
quotes, `bind_quoted` and hygiene with aliases. The whole C-18 gated suite passes.

## `edit.input`: paired runs
`IRIDIS_PERF_EDIT` with `IRIDIS_PERF_EDIT_LINES=10000`, in a trusted project directory
(`IRIDIS_PERF_EDIT_DIR`), 200 keys per run, llvmpipe, release builds of `main` and of this
branch. Six rounds, alternating which binary goes first, load average 6–11. The macro panel
is closed (`macro_edited` returns at its first line).

| Metric (p95, median of 6 runs) | main | branch |
|---|---:|---:|
| `input_work_ms` | 3.78 | 3.81 |
| `input_painted_ms` | 15.33 | 15.29 |
| `input_handled_ms` | 1.24 | 1.24 |
| `input_work_frames_p95` | 0.23 | 0.23 |
| `input_painted_frames_p95` | 0.92 | 0.92 |
| lost keystrokes | 0 | 0 |

Unchanged. Startup is untouched too: the panel, the service and the VM are still created on
the first Toggle.
