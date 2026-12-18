# C-05 — A test run overlapping an Expert recompile, with and without priority control

Ticket C-05 · Acceptance: "with a test run and an Expert recompile overlapping on the Phoenix
fixture, the test's wall time is measurably closer to its solo time than without priority
control (report both)" · Decisions: ADR 0171 (mechanism, policy), ADR 0170 (queue) · Code:
`crates/ide-lsp/examples/priority_overlap.rs`

> **Agent measurements on a shared machine, informational per tickets §3.5.** Other agents
> were building and testing on the same host throughout (load average 8–25). The runs below
> are interleaved trial by trial, so that load spreads over every mode. Even so, read the
> spreads, not just the medians.

## Method

**Machine:** Intel i7-11850H, 8 cores / 16 threads, Ubuntu 24.04, Linux 6.8, no root,
`RLIMIT_NICE` 0 (so `priority_restorable()` is false). Elixir 1.20.5 / OTP 29.2, and Expert
0.2.6 from the A-10 cache. The experiment ran pinned to `taskset -c 12-15`, four logical CPUs
whose SMT siblings are 4–7, which other work used.

**Fixture.** The repository has no Phoenix fixture, and `fixtures/` is protected. The script below
generates one: Phoenix 1.8.19 with `--no-ecto --no-mailer`, plus 64 generated async ConnCase tests
that each render `/` 3,000 times. `mix test` then takes about 13 s on four CPUs (about 8 s and
92 CPU-seconds unpinned).

```sh
# setup.sh <dir>: run once; MIX_HOME is private to the experiment.
. ~/.local/iridis-toolchains/env.sh
export MIX_HOME=$DIR/mixhome
mkdir -p $MIX_HOME/archives && cp -r ~/.mix/archives/hex-2.8.0 $MIX_HOME/archives/
mix archive.install hex phx_new --force
yes n | mix phx.new phx_fixture --no-ecto --no-mailer --no-install
cd phx_fixture && mix deps.get
for i in $(seq 1 64); do cat > test/phx_fixture_web/load_${i}_test.exs <<EOF
defmodule PhxFixtureWeb.Load${i}Test do
  use PhxFixtureWeb.ConnCase, async: true
  test "renders the home page repeatedly", %{conn: conn} do
    for _ <- 1..3000, do: assert html_response(get(conn, ~p"/"), 200) =~ "Phoenix"
  end
end
EOF
done
MIX_ENV=test mix compile
```

**Run.** `taskset -c 12-15 priority_overlap <fixture> 7 solo,off,low,idle [--dynamic]` (release
build). Each trial runs every mode once:

- `solo`: `mix test` through `JobQueue` (`JobKind::Test`), with nothing else running.
- `off`: delete `.expert/`, start an `ide_lsp::Session` so Expert does a full engine build of
  the project and its deps, wait for its `Building phx_fixture` progress plus 2 s, then run
  the same test. No priority control.
- `low` / `idle`: the same, with `queue.add_background(session.priority_handle())`. The
  default policy here is `Fixed`: lowered at registration. With `--dynamic`, Expert is lowered
  when the test starts and restored when it ends. Restoring fails here, which does not
  matter, because each run starts a fresh Expert.

"Expert CPU" is the user plus system time of the Expert server and all its descendants
(engine nodes included, found by parent PID), counted only while the test runs.

## Results

Test wall time, 7 interleaved trials per mode. *Paired* is each trial's time divided by
the same trial's solo time.

**Fixed policy** (what Linux without `CAP_SYS_NICE` uses):

| mode | median (s) | min | max | ÷ solo (median of paired) | Expert CPU during the test, median (min–max) |
|---|---:|---:|---:|---:|---:|
| solo | 13.71 | 12.98 | 20.22 | 1.00 | – |
| off | 16.23 | 15.34 | 31.78 | **1.18** | 10.9 s (9.1–17.5) |
| low | 14.94 | 14.27 | 23.14 | **1.11** | 5.4 s (4.3–10.7) |
| idle | 14.48 | 13.89 | 17.16 | **1.05** | 5.5 s (4.6–6.5) |

**Dynamic policy** (`--dynamic`: lowered when the test starts, which is what macOS, Windows
and privileged Linux use):

| mode | median (s) | min | max | ÷ solo (median of paired) | Expert CPU during the test, median (min–max) |
|---|---:|---:|---:|---:|---:|
| solo | 13.00 | 12.85 | 13.85 | 1.00 | – |
| off | 15.88 | 15.36 | 16.92 | **1.21** | 10.0 s (8.7–12.1) |
| low | 14.52 | 14.09 | 15.24 | **1.10** | 6.4 s (5.2–7.0) |
| idle | 14.34 | 13.86 | 14.50 | **1.08** | 5.7 s (4.2–6.5) |

**Control: dynamic, before the per-thread fix** (4 trials). `ide-proc` then reniced only the
thread whose TID is the PID, so the engine's running schedulers kept nice 0:

| mode | median (s) | ÷ solo (paired) | Expert CPU during the test |
|---|---:|---:|---:|
| solo | 13.20 | 1.00 | – |
| off | 15.51 | 1.16 | 9.7 s |
| low | 14.95 | 1.15 | 8.7 s |

## Reading

- **Acceptance met.** With priority control at the default `Low`, the test costs about
  10% over solo, against about 20% without control. With `Idle` it costs 5–8% over solo.
  In both runs every `low` and every `idle` trial beat the `off` run of the same trial (7 of
  7). Expert's CPU during the test roughly halves (10–11 s → 5–6 s).
- **Why not all the way to solo.** `mix test` does not keep four CPUs busy all the time:
  there is serial start-up, compilation checks and ExUnit's tail. Expert legitimately uses
  CPU the test leaves idle, which is why it still gets about 5 s even at nice 19. What remains is
  memory and cache contention and SMT siblings, which nice cannot remove.
- **The per-thread fix is what makes dynamic lowering work at all.** Before it, lowering an
  already-running Expert changed almost nothing (8.7 s against 9.7 s of Expert CPU). The `Fixed` policy
  happened to work before the fix only because Expert's engine node was forked after the
  lowering, from the single-threaded `erl_child_setup`, and so inherited nice 10.
- An earlier 5-trial run, made before the per-thread fix while load peaked at 25, showed no
  wall-time difference (off 1.05, low 1.06, idle 1.11 paired), while Expert CPU still dropped
  from 10.4 s to 6.2 s. Under that much external load the four CPUs were shared with other agents'
  work, and the signal was lost in the noise.

## Not measured

- macOS (Darwin background state) and Windows (priority class): no machines here. Both
  mechanisms are process-wide by documentation, so the per-thread issue is Linux-only.
- Unpinned runs on 16 logical CPUs. Expert's engine build uses about 2.4 CPUs (240% in
  `top`), so the 16 CPUs had room for both, apart from other agents' load. No
  difference was visible there (an earlier exploratory run).
