# C-18 live macro expansion viewer: performance

Measured on 2026-12-19 on the shared Linux machine: 16 cores, load average 12–18 from
other lanes. Elixir 1.20.5 / OTP 29.2. Fixtures:
- `fixtures/library`, compiled, as `scratchpad/c18/lib`;
- a generated Phoenix 1.8 app, `shop`, with a `ProductController`, an embedded-schema
  `Shop.Catalog.Product` and compiled deps. It sits outside the repo, because the
  `phoenix-with-deps` fixture has no `_build`.

Decisions: ADRs 0500–0505. The budget proposal is ADR 0505. C-18b (ADRs 0580–0584) has since removed the 200 ms pause and replaced the budget: `docs/perf/c-18b-macro-realtime.md`.

## What the editor pays
`edit.input` is not re-measured, for two reasons:
- While the panel is closed, nothing of C-18 runs.
- While it is open, the editor's existing `SessionChanged`/`ActiveChanged` handlers store
  one `Instant`.

The cursor is read, the text copied and the request sent once, when the 200 ms pause
ends. Startup is untouched: the panel entity, the service thread and the VM are created
on the first Toggle. So no paired main-vs-branch runs were needed (the lane's rule: only
when startup or the keystroke path change).

## In the app: `IRIDIS_PERF_MACRO` driver
Release build, `iridis-linux-run:spike`, llvmpipe under Xvfb at 1680×1000. Each run made
21 edits that type `-` and remove it again, through `Window::dispatch_keystroke`.
- `fired` is when the pause ended.
- `applied` is when the result was in the panel's state.
- `painted` is the frame after it.

| Scenario | first expansion (VM boot) | applied p50 / p95 | pause_to_panel p50 / p95 / max | key_to_panel p95 |
|---|---:|---:|---:|---:|
| library `lib/sample_bank/macros.ex:14:32` (`defconst`, authoring) | 883 ms (798) | 22.6 / 47.7 | 108.0 / 110.3 / 111.8 | 309.9 |
| library, after merging main (DBG-02 helper) | 834 ms (728) | 20.1 / 63.8 | 108.0 / 113.9 / 151.8 | 314.0 |
| library, earlier build | 963 ms (862) | 19.9 / 28.7 | 108.1 / 110.6 / 111.0 | 310.7 |
| phoenix `lib/shop_web.ex:21:22` (`controller/0`, authoring) | 1,627 ms (1,480) | 35.5 / 46.0 | 102.1 / 111.4 / 139.8 | 311.2 |
| library, macro raises (1 edit) | 1,059 ms (957) | 29.8 | 104.8 | 304.9 |
| phoenix call site `use ShopWeb, :controller` | 958 ms (858) | – | – | – |
| phoenix call site `embedded_schema` | 997 ms (892) | – | – | – |

Errors: 0 in the authoring runs. In the "raises" run the 1 error is intended: the panel
shows the error card, and the source is underlined at line 13.

Under Xvfb a frame wait is ~48 ms, and `painted` includes two of them. The UI thread's
share is `applied − service`, about 10–30 ms, mostly `EditorState::set_value` layout and
re-highlighting the output.

Reproduce:
```sh
IRIDIS_TRUST_FOR_PERF=1 IRIDIS_PERF_MACRO=lib/sample_bank/macros.ex:14:32 \
IRIDIS_PERF_MACRO_TYPE=- IRIDIS_PERF_MACRO_EDITS=21 IRIDIS_PERF_MACRO_OUT=/tmp/m.json \
  target/release/iridis fixtures/library     # after `mix compile` in the fixture
```
`IRIDIS_PERF_MACRO_HOLD=1` keeps the window open after the run, for screenshots. An
untrusted folder reports `{"blocked": "untrusted"}` and runs nothing.

## The service alone: gated tests
`IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test macro_elixir -- --ignored`. This is
a debug host build; the VM's share is the same as in release. Three back-to-back runs:

| Case | run 1 (burst) | run 2 | run 3 (quiet) |
|---|---:|---:|---:|
| VM boot (library) | 3.24 s | 2.74 s | 0.69 s |
| library authoring edit → expansion p95 (VM share) | 70.6 (56.3) ms | 67.6 (44.7) ms | 14.7 (10.7) ms |
| `use ShopWeb, :controller` (VM share) | 94.6 (90.5) ms | 21.0 (19.4) ms | 18.7 (17.3) ms |
| `embedded_schema` (VM share) | 34.2 (33.5) ms | 12.5 (10.2) ms | 12.6 (11.5) ms |
| phoenix authoring edit → expansion p95 | 63.0 ms | 20.7 ms | 16.8 ms |

On a quiet machine an expansion costs 11–19 ms, most of it in the VM. The two prints
(ADR 0503) cost 2–5 ms of that. The tests also cover:
- the kill switch: an endless loop in a macro answers `TimedOut` at its 1 s deadline, and
  the VM is up again for the next request;
- an untrusted folder: the service refuses to start;
- the mapping and hygiene results (12 unit tests in `ide-runtime::macros`).

## Budget (ADR 0505, exact text for `perf/budgets.toml`)
```toml
# Live macro expansion (C-18, ADRs 0500-0505): from the end of the 200 ms typing pause to
# the frame showing the new expansion, editing a macro's quote body (authoring mode) in a
# warm scratch VM. Measured by the IRIDIS_PERF_MACRO driver (`pause_to_panel_ms`), release
# build, with the fixture compiled:
#   IRIDIS_TRUST_FOR_PERF=1 IRIDIS_PERF_MACRO=lib/sample_bank/macros.ex:14:32
#   IRIDIS_PERF_MACRO_TYPE=- IRIDIS_PERF_MACRO_EDITS=21 iridis fixtures/library
# 2026-12-19, llvmpipe under Xvfb, load ~15: p95 110.3 ms (phoenix shop_web.ex 111.4 ms).
[[budget]]
metric = "macro.expand"
fixture = "library"
percentile = 95
unit = "ms"
threshold = 150.0
```
