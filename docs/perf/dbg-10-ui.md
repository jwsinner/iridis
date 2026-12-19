# DBG-10 — Debugger UI: measurements

Ticket DBG-10, ADRs 0550–0558. Code: `crates/ide-ui/src/debug_ui/`, with the driver in
`debug_ui/perf.rs` and `debug_ui/workspace_glue.rs` (ADR 0557).

**Machine:** the Linux development machine (i7-11850H, 16 hardware threads, 32 GiB),
shared with other agents. Each table gives the 1-minute load average.
- **Toolchain:** Elixir 1.20.5 on OTP 29.2.
- **GUI:** release builds in Docker `iridis-linux-run:spike`, under Xvfb at 1440×900, with
  llvmpipe (software) rendering.
- **App:** a compiled copy of `fixtures/phoenix` (deps from the local Hex cache,
  `HEX_OFFLINE=1`).

## The UI thread never waits on the VM

- **The path:** the engine's events and answers are decoded on `ide-debug`'s worker and
  waiter threads. The model is published as an immutable snapshot (`ArcSwap`, ADR 0532).
- **The UI thread:** `DebugService` wakes on the session's notify and takes the snapshot
  (`Arc` clones). It diffs it by pointer against the last one (stops, breakpoints, paused
  set) and redraws.
- Variable trees are parsed one level at a time when a node opens. Rows are drawn by
  `uniform_list`. Nothing on the UI thread blocks on the VM or the socket.

**Frame timeline under load** (`IRIDIS_PERF_DEBUG=timeline:<out.json>`, ADR 0557):
- After the first stop, every frame is recorded, with a redraw each frame.
- Then a **storm** of 200 concurrent `GET /products`, each pausing at the breakpoint in
  `ProductController.index/2` and resumed once it is shown.
- Then **8 request loops for 10 s**, each stop resumed once shown.

Three runs, load 16–21:

| | run 1 | run 2 | run 3 |
|---|---:|---:|---:|
| frames recorded | 631 | 631 | 631 |
| frame gap p50 / p95 / max | 16.0 / 16.0 / 16.7 ms | 16.0 / 16.0 / 16.2 ms | 16.0 / 16.0 / 16.6 ms |
| gaps over 33 ms | 0 | 0 | 0 |
| stops shown | 2,636 | 2,697 | 2,699 |
| storm: peak paused, all paused → shown | 200, 80 ms | 200, 96 ms | 200, 80 ms |
| hit → UI thread p50 / p95 | 1.3 / 7.7 ms | 0.8 / 19.0 ms | 1.1 / 5.3 ms |
| hit → shown (presented) p50 / p95 | 24.8 / 28.7 ms | 24.3 / 39.3 ms | 26.2 / 27.9 ms |
| UI time per snapshot p50 / p95 / max | 76 µs / 2.7 / 6.9 ms | 66 µs / 1.6 / 3.0 ms | 80 µs / 1.7 / 3.3 ms |

- **No frame was late**, with 200 processes paused at once and ~270 stops a second. The
  60 Hz pacing held: the largest gap was 16.7 ms.
- Most of hit → shown is frame waits: a stop that reaches the UI thread just after a frame
  waits for the next one, then for its presentation.
- The p95 of the UI's time per snapshot (1.6–2.7 ms) is the storm's snapshots, with up to
  200 paused processes in the diff.
- An earlier set ran with the window capped at the inactive-window rate (Xvfb has no
  window manager), at load 15–21. Frame gaps were 48 ms, 0 gaps were over 50 ms, and
  hit → shown p50 was 81–86 ms. The drivers now opt out of the cap, as the edit and save
  drivers do (ADR 0557).

## perf-e2e (proposed scenarios, ADR 0557)

`cargo xtask perf-e2e --exe target/release/iridis --scenario <name> --scenarios-file <proposed toml>`,
7 runs after 1 warm-up each:

| Scenario | Metric | p50 | p95 | load |
|---|---|---:|---:|---|
| `debug-break-phoenix` | `debug.break_shown` (VM hit → frame presented) | 47.4 ms | 68.7 ms | 20–29 |
| `debug-step-phoenix` | `debug.step_shown` (Step Over sent → next stop presented) | 64.4 ms | 95.4 ms | 29 |

- `compile.redundant` and `vm.restart` were 0 in both.
- Both include two frame waits and llvmpipe drawing the panel, the execution line and the
  inline values. The engine share is budgeted separately: `debug.break` and `debug.step`
  in the gated session test (DBG-03, DBG-04: p95 1.73 ms for a step on phoenix).
- **Earlier runs, before the frame cap was lifted (load 14–28):**
  - `debug.break_shown`: p50 62.4 ms, p95 73.1 ms.
  - `debug.step_shown`: p50 = p95 = 96.0 ms, i.e. exactly two 48 ms frames.
- **Debug build:** hit → shown was 54–64 ms.

## `edit.input` does not regress

`IRIDIS_PERF_EDIT` (ADR 0153): a 10k-line file and 200 keystrokes, with a fresh data
directory per run.
- **Pairing:** release `main` (5aa844b) against this branch, interleaved per round.
- **Measure:** each run's p95, in ms.

| round | load | main work | branch work | main painted | branch painted | lost |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 1.8 / 2.4 | 5.94 | 5.85 | 10.44 | 10.43 | 0 / 0 |
| 2 | 2.4 / 2.7 | 5.55 | 5.61 | 10.68 | 11.24 | 0 / 0 |
| 3 | 3.0 / 2.0 | 5.87 | 4.43 | 10.58 | 16.42 | 0 / 0 |
| 4 | 11.8 / 17.9 | 7.22 | 6.27 | 18.80 | 18.25 | 0 / 0 |
| 5 | 20.6 / 22.1 | 6.99 | 5.85 | 17.78 | 17.98 | 0 / 0 |
| 6 | 20.9 / 24.7 | 6.15 | 6.38 | 18.39 | 18.68 | 0 / 0 |
| **median** | | **6.05** | **5.85** | **14.23** | **17.20** | 0 |

- **Work** (handling plus that frame's draw) is the same: 5.85 vs 6.05 ms, 0.35 frames.
- **Painted** follows the load. Rounds 4–6 ran at load 12–25 for both binaries, and the
  paired values there are within 0.6 ms of each other.
- Round 3's branch run is a pacing outlier: its p50 was 2.81 ms against ~5 ms in the
  other runs, and its p95 was one frame later.
- **Editor changes on the keystroke path:** none. Breakpoint and execution marks are line
  decorations, set only when the debug model changes. Inline values are an inlay provider
  that is called only when the editor refreshes its hints. The active-line colour is now
  translucent, which is a constant, not work.

## Reproduce

```sh
. ~/.local/iridis-toolchains/env.sh
# Timeline (writes the JSON, then quits):
IRIDIS_TRUST_FOR_PERF=1 HEX_OFFLINE=1 PORT=4000 \
  IRIDIS_PERF_DEBUG=timeline:/tmp/tl.json IRIDIS_PERF_DEBUG_STORM=200 \
  IRIDIS_PERF_DEBUG_THREADS=8 IRIDIS_PERF_DEBUG_SECS=10 \
  target/release/iridis /path/to/phoenix-copy /path/to/phoenix-copy/lib/shop_web/controllers/product_controller.ex
# perf-e2e, with the scenarios of ADR 0557 in a file:
cargo xtask perf-e2e --exe target/release/iridis --scenario debug-break-phoenix --scenarios-file dbg.toml
cargo xtask perf-e2e --exe target/release/iridis --scenario debug-step-phoenix --scenarios-file dbg.toml
# edit.input:
IRIDIS_DATA_DIR=$(mktemp -d) IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_LINES=10000 target/release/iridis /tmp/empty
```
