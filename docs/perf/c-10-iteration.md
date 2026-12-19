# C-10 fast iteration loop: performance

Measured 2026-12-18 on the shared Linux machine (i7-11850H, 16 threads), release builds.
Elixir 1.20.5 / OTP 29.2, Expert 0.2.6. Decisions are in ADRs 0470–0474.

- **Load:** the load average (1 min) was 1.5–12 during the `s2f.app` rounds and 0.7–2.4
  during the startup rounds. Other lanes were building at times. The machine was loaded and the numbers are medians of
  rounds; each table says which rounds.
- **GUI runs:** they used `iridis-linux-run:spike` under Xvfb, on Intel (Mesa ANV, warm
  shader cache) and on software (llvmpipe).
- **Hex:** offline (`HEX_OFFLINE=1`), from the local cache. Nothing contacted hex.pm. The
  scenario's project copy had `deps/` and the esbuild/tailwind binaries pre-seeded from an
  earlier copy, so the watchers downloaded nothing.
- **Binaries:**
  - **new** is `ticket/c-10-iteration` at 425bc0e, the s2f binary. The merge with main
    afterwards brought only C-15 (package removal), which is outside this path.
  - **main** is the merge base c0a73e6.

## `s2f.app`: save → the running Phoenix app reflects the change (ADR 0472)

Scenario `s2f-app-phoenix` (proposed in ADR 0472), run from a copy of the scenarios file:
`cargo xtask perf-e2e --exe <release iridis> --scenarios-file <copy> --scenario
s2f-app-phoenix --runs 5`, two rounds per renderer, interleaved (sw, Intel, sw, Intel).

Each run:
1. **Open:** `fixtures/phoenix` (warm copy: `_build/dev` and `deps/` kept), trusted, with
   `index.html.heex` open.
2. **Run:** `mix phx.server` as the Run button starts it.
3. **Wait:** for `GET /products` to answer 200 and for Expert to settle.
4. **Edit:** type a marker at the top of the template and save.
5. **Request:** make the request a browser's LiveReload would make.
6. **End:** quit when the frame showing *reloaded* is drawn and the response contains the
   marker.

| Renderer | `s2f.app` p50 / p95 (ms) | IDE (`s2f.app.ide`) p50 / p95 (ms) | toolchain p50 / p95 (ms) | runs |
|---|---:|---:|---:|---:|
| software | 164.4 / 170.2 | **29.8 / 34.4** | 133.9 / 139.5 | 10 |
| Intel | 187.4 / 196.2 | **67.0 / 74.6** | 120.7 / 128.3 | 10 |

The proposed budget is `s2f.app.ide` p95 ≤ 100 ms on `phoenix` (ADR 0472). `vm.restart` was
0 in every run, warm-ups included (the suite counted 22 runs). Each run started its VM
once. `compile.redundant` was 0.

**Where the time goes** (one round of 5 runs per renderer, from the traces; medians, max in
brackets):

| Renderer | save → request (IDE) | request → compile event (toolchain) | event → frame drawn (IDE) | total |
|---|---:|---:|---:|---:|
| software | 3.8 (7.4) | 134.1 (139.5) | 23.6 (30.9) | 163.2 |
| Intel | 28.5 (33.3) | 119.9 (125.2) | 41.1 (57.2) | 189.6 |

- **save → request:** the editor's save (write, then `Saved` on the UI thread), then the
  driver's request from a background thread. On Intel under Xvfb the `Saved` event waits
  for the UI thread to come back from the present of the typing's last frame: 16.7 ms, one
  frame, in several runs. This is the Xvfb copy-back present of ADR 0434, the same for any
  save. C-10 adds nothing here: its `Saved` handler scans a vector.
- **request → compile event:** Phoenix's code reloader compiles the template in the
  running VM. Mix then broadcasts on its pub/sub and the listener thread reads the frame.
  This is toolchain time (ADR 0111). The listener's share is a loopback connect and one
  read.
- **event → frame drawn:** the listener sends the event to the UI thread, which updates
  the session's state and badge, draws a frame, and marks at the *next* frame's callback.
  The conservative mark of ADR 0472 counts up to one frame interval more than the frame
  that showed the badge. Intel's presents are vsync-paced under Xvfb.

**What a user waits for in a browser** (information, not measured here): LiveReload's
reload follows the file change and is outside the IDE. The IDE's badge does not wait for
the browser. It changes when the VM has the code, so the badge can turn *reloaded* before
the page has re-rendered.

## IEx `recompile` (gated test, `ide-runtime/tests/reload_elixir.rs`)

`IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test reload_elixir -- --ignored`,
`iex -S mix` on a copy of `fixtures/otp` in a PTY:

| Elixir / OTP | `recompile` sent → compile event (ms) | → `:ok` printed (ms) |
|---|---:|---:|
| 1.20.5 / 29.2 | 9.3, 25.3 (two runs) | 15.7, 41.6 |
| 1.19.7 / 28 | 68.4 | 129.3 |

The event comes from the VM's own pid, and the VM is the same process before and after
(no restart).

The test also checks three other cases:
- **`:noop`:** nothing changed, so there is no event.
- **Syntax error:** IEx prints `CompileError` with the file, then `:error`. There is no
  event and the VM stays alive.
- **`mix compile` in another process:** its event carries that process's pid, so it is not
  counted as this session's load.

Elixir 1.18.4 is outside the toolchain window (the doctor marks it not usable). Its
directory format is written and unit-tested, but it was not run.

## Open path and keystrokes (no regression)

C-10 adds nothing to the open path or to keystrokes:
- **Listener:** it starts with the first run or IEx session, not on open.
- **Open:** `Workspace::new` creates one channel and one idle task.
- **Saves:** the save handler scans the (usually empty) session list.
- **Untouched:** the editor's input path.

Startup and time to work, main vs new, software, 3 rounds × 5 runs, interleaved. Each cell
is the median of the rounds' p50, with the worst round's p95 in brackets (ms):

| Metric | main | new | Δ |
|---|---:|---:|---:|
| `launch.cold` (`launch-empty`) | 76.8 (111.7) | 77.1 (100.8) | +0.3 |
| `ttw.s1.git` (`ttw-library-git`) | 99.9 (119.9) | 92.3 (109.2) | −7.6 |
| `ttw.s2.git` | 125.6 (147.5) | 119.7 (142.8) | −5.9 |

The load average was 0.7–2.4 during these rounds. The differences are within round-to-round
noise: main's own rounds spread over 76–92 ms for `launch.cold` and 89–103 ms for
`ttw.s1.git`.

`ttw-library-cold` (with `lsp.expert_ready` in its `exit_after`) timed out at 300 s in the
container on both binaries. With fresh app data, Expert never became ready there. The git
variant opens the same project and file, and its `exit_after` ends at the syntactic stages,
so it was used instead.

`edit.input` was not re-measured, because no code on the keystroke path changed.

## Reproduce

```sh
# Release binary (GUI crates build in iridis-linux-build:spike), then in iridis-linux-run:spike
# (Xvfb; Intel: --device /dev/dri and the render/video groups, --gpu intel --shader-cache warm):
cargo xtask perf-e2e --exe target/release/iridis --scenarios-file <copy with ADR 0472's text> \
  --scenario s2f-app-phoenix --runs 5
cargo xtask perf-e2e --exe <main|new> --scenario launch-empty,ttw-library-git --runs 5
# Gated IEx test (Elixir 1.19 and 1.20 on PATH in turn):
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test reload_elixir -- --ignored --nocapture
# In the app: the log lines "iterate: listening for Mix compile events on port N (K keys)",
# "iterate: Mix compiled N module(s) of :app in OS process P (env)", "iterate: Runtime(n)
# loaded the change X ms after the save", "perf: app driver: …".
```
