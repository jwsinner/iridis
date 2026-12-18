# A-07 follow-up: `setsid` descendants and crash cleanup, cost and behaviour

ADRs 0210 (membership), 0211 (crash reaper), 0212 (CI, proposed). Code: `crates/ide-proc`.

> These are agent measurements on a shared machine, so they are informational
> (tickets §3.5). Other agents were building and testing throughout (load average 3–14),
> so instruction counts are the authoritative before/after. Wall-clock runs are interleaved
> round by round so that load spreads over every variant.

**Machine:** Intel i7-11850H, 8 cores / 16 threads, Ubuntu 24.04, Linux 6.8, no root, about
520 processes. Base: commit `149e1a6` (benchmarks added, no behaviour change). Head: this
branch.

## Instruction counts (Callgrind, `cargo xtask bench instr --package ide-proc --base 149e1a6`)

The benchmarks run inside the `iridis-bench:valgrind` container, which has its own PID
namespace and so only a few processes. They count user-space instructions of the
supervising process. Kernel work and children are not counted.

| Benchmark | Base (Ir) | Head (Ir) | Change |
|---|---:|---:|---:|
| `spawn.sh_exit`: `Supervisor::spawn` of `sh -c 'exit 0'`, reaper already running | 6,304 | 5,707 | −9.5% |
| `stop_exited.exited_root`: `stop` of a tree whose root has exited (two scans) | 72,378 | 43,528 | −39.9% |
| `live_processes.three`: one leak check on a live three-process tree | 49,847 | 32,591 | −34.6% |

The first head version, before the scan was rewritten, regressed both scan benchmarks by
14–17%. The causes were parsing the start-time field, and collecting every process before
selecting. The profile also showed `read_dir`'s per-entry name allocation and the
`split`-based parser as most of the scan's cost. The scan now uses `getdents64` + `openat`
into stack buffers, keeps names inline and skips fields by hand (ADR 0210 D5).

## Wall clock, children included

`measure` harness (scratch, not committed): 300 jobs per run of spawn → `wait` → `stop`,
all `sh -c 'exit 0'`, pipes null, and 5 interleaved rounds of base / head / head with
`IRIDIS_PROC_CRASH_CLEANUP=off`. Load average 3–8. The table gives the median across rounds
of each run's p50, with the range of the five p50s in brackets.

| Step | Base | Head (reaper on) | Head (reaper off) |
|---|---:|---:|---:|
| `spawn` | 140.3 µs [138.7–179.0] | 142.6 µs [140.1–156.2] | 141.6 µs [138.8–148.5] |
| `wait` (root exit + one scan) | 1,936 µs [1,918–2,152] | 1,839 µs [1,834–2,011] | 1,845 µs [1,810–1,959] |
| `stop` of the exited tree (two scans) | 3,403 µs [3,361–3,665] | 3,224 µs [3,200–3,512] | 3,220 µs [3,155–3,419] |

First spawn in a fresh process, which starts the reaper (15 fresh processes, p50 [min–max]):
base 162 µs [108–447], head 366 µs [206–535], head with the reaper off 148 µs [80–233].

Tails: with the reaper on, one run of three showed a p99 of 1.8 ms for `spawn` (against
0.2 ms off), and the other two did not. That is consistent with an occasional wake-up of
the reaper landing on the spawning CPU under load. The means of the other two runs were
within 2%.

criterion (`benches/wall_proc.rs`, means) is too noisy on this machine to separate the
variants. At load 6–14, back-to-back `spawn_wait_stop` runs measured 18.2 ms with the
reaper, 6.8 ms without it and 7.0 ms on base. At load 4–8, three interleaved 3 s runs
measured 5.30 / 5.29 / 5.70 ms with it and 5.63 / 6.71 / 5.52 ms without. Use the reserved-core runner (`cargo xtask bench wall`) for gating numbers.

## Reaper footprint

One per IDE process, started at the first owned spawn. `comm` is `iridis-reaper`, `argv[0]`
`iridis-proc-reaper`. RSS is 1.9 MB, of which 128 kB is anonymous, and PSS is 349 kB
(`/proc/<pid>/smaps`). It sleeps in `poll` on the IDE's pidfd and its socket, and does no
periodic work.

## Behaviour

| Scenario | Base | Head |
|---|---|---|
| Real BEAM, port program ignoring SIGTERM and EOF, `stop(grace 3 s)` | `Graceful` in 45 ms, `remaining: []`, port program **still running** | `Forced` after 3.04 s; node, `erl_child_setup` and port gone |
| A-07 Phoenix acceptance test (`iex --sname … -S mix phx.server`, esbuild + tailwind) | Fails: "watchers not seen: [beam.smp]" | Passes; stop `Graceful` in 31 ms, nothing left, epmd running |
| `kill -9` of the supervising process, stand-in tree (group member, setsid grandchild, attached and orphaned stubborn port programs, `epmd`, daemon) | All six owned processes survive (reaper off) | All gone 1.025–1.026 s after the kill (5 runs); `epmd` and the daemon survive; the reaper exits |
| `kill -9` of the supervising process, real BEAM with `-sname` and a stubborn port | — | Node, `erl_child_setup`, port gone after 1.07 s; `epmd` running |

The 1 s is the reaper's grace period (`reaper::GRACE`). The stubborn port programs ignore
SIGTERM, so they go in the freeze-and-kill round that follows.

## Commands

```sh
cargo xtask bench instr --package ide-proc --base 149e1a6
cargo test -p ide-proc --test unix -- --nocapture ide_crash
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-proc --test elixir -- --ignored --nocapture \
  port_program ide_crash
# Phoenix: a generated fixture with `mix esbuild.install` and `mix tailwind.install` done
PORT=4793 IRIDIS_PHOENIX_FIXTURE=<fixture> IRIDIS_ELIXIR_TESTS=1 \
  cargo test -p ide-proc --test elixir -- --ignored --nocapture phoenix
```

## Not measured

- macOS: compile-checked only (`cargo clippy --target aarch64-apple-darwin -p ide-proc
  --all-targets`). The kqueue `NOTE_EXIT` wait, the `__mod_init_func` constructor and
  `proc_pidinfo` start times have not run.
- Windows: unchanged (Job Objects), compile-checked in the `iridis-xwin:spike` image.
- Linux kernels older than 5.3 (no `pidfd_open`): the reaper falls back to checking
  `getppid` once a second, and tracked processes are signalled by PID. Not run.
