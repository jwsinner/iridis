# Reference machines and the perf runner

Protected path (tickets.md §3.6). Results that gate merges come from these machines only
(tickets.md §3.5). Agents run the same commands locally, but their numbers are
informational.

## Linux reference machine (founder's development machine)

Recorded 2026-12-18 from `/proc/cpuinfo`, `lscpu`, `/proc/meminfo` and `lsblk`.

| | |
|---|---|
| CPU | 11th Gen Intel Core i7-11850H @ 2.50 GHz (Tiger Lake-H), 8 cores / 16 threads, 0.8–4.8 GHz, AVX-512 |
| SMT siblings | logical CPUs n and n+8 share a core (0/8, 1/9, … 7/15) |
| Caches | L1d 48 KiB/core, L2 1.25 MiB/core (10 MiB), L3 24 MiB shared |
| RAM | 32 GB (`MemTotal` 32 039 204 kB) |
| Disk | KIOXIA KXG60ZNV512G NVMe, 512 GB (LVM, ext4 root) |
| OS | Ubuntu 24.04.3 LTS, kernel 6.8.0-142-generic, systemd 255 |
| Frequency driver | `intel_pstate`, governors `performance` / `powersave` (default `powersave`), turbo on |
| `perf_event_paranoid` | 1 (user-space `perf stat` works without root) |
| Valgrind | not installed on the host; `cargo xtask bench instr` uses the `iridis-bench:valgrind` Docker image (perf/docker/valgrind.Dockerfile, ~260 MB). Install `valgrind` for the runner (below) |

Speed-of-light analyses (tickets.md §3.3) cite this machine as "the Linux reference".

## macOS reference machine

TBD (founder): model, chip, RAM, disk, macOS version. Runs `just perf-e2e` weekly and at
milestone exits; results go to `perf/results/macos/` through a PR.

## Windows reference machine

TBD (founder): model, CPU, RAM, disk, Windows version, Defender exclusions (if any; they
change process-start times and must be recorded). Runs `just perf-e2e` weekly and at
milestone exits; results go to `perf/results/windows/` through a PR.

## Setting up the self-hosted runner (Linux, founder, needs root)

Until this exists, the instruction-count gate runs on a hosted runner and the wall-clock and
nightly jobs are skipped (ADR 0005, ADR 0042). Steps:

1. **Own OS user.** Agents must not be able to change the runner or its results.

   ```sh
   sudo useradd --create-home --shell /bin/bash iridis-runner
   sudo apt-get install -y valgrind build-essential pkg-config git
   sudo -iu iridis-runner sh -c 'curl --proto =https -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal'
   ```

   Install the GitHub Actions runner as `iridis-runner` in `/home/iridis-runner/actions-runner`
   (repository → Settings → Actions → Runners → New self-hosted runner), with labels
   `self-hosted,linux,iridis-perf`, and install it as a service (`sudo ./svc.sh install
   iridis-runner`). `/home/iridis-runner` stays mode 700: the founder's and agents' accounts
   can't write to it. Verify from an agent session: `touch /home/iridis-runner/x` must fail
   (tickets.md A-01 acceptance).

2. **Reserved cores.** Reserve physical cores 6 and 7 (logical CPUs 6, 7, 14, 15) for the
   runner and keep everything else off them:

   ```sh
   sudo systemctl set-property --runtime=false user.slice   AllowedCPUs=0-5,8-13
   sudo systemctl set-property --runtime=false system.slice AllowedCPUs=0-5,8-13
   sudo systemctl edit actions.runner.<owner>-iridis.<name>.service
   #   [Service]
   #   AllowedCPUs=6,7,14,15
   ```

   (The runner service is in `system.slice`; its own `AllowedCPUs` is applied to the unit.
   If systemd refuses a unit wider than its slice, move the unit into its own slice:
   `Slice=iridis-perf.slice` with `AllowedCPUs=6,7,14,15`.) Builds use all four reserved
   CPUs; measurements are pinned to CPU 7 with its sibling 15 idle, via the repository
   variable `IRIDIS_BENCH_CPUS=7` (the harness runs the benchmark under `taskset -c 7`).

3. **Frequency governor and turbo, for the job's duration.** Install this root-owned script
   as `/usr/local/sbin/iridis-bench-cpu` (mode 755, owner root) and let the runner user run
   it without a password: `echo 'iridis-runner ALL=(root) NOPASSWD: /usr/local/sbin/iridis-bench-cpu'
   | sudo tee /etc/sudoers.d/iridis-bench`.

   ```sh
   #!/bin/sh
   # iridis-bench-cpu lock|unlock — fixed frequency on the reserved cores while benchmarking.
   set -eu
   CPUS="6 7 14 15"
   case "${1:-}" in
     lock)   gov=performance; turbo=1 ;;
     unlock) gov=powersave;   turbo=0 ;;
     *) echo "usage: $0 lock|unlock" >&2; exit 2 ;;
   esac
   for c in $CPUS; do
     echo "$gov" > "/sys/devices/system/cpu/cpu$c/cpufreq/scaling_governor"
   done
   # intel_pstate: no_turbo is machine-wide; it is restored on unlock.
   echo "$turbo" > /sys/devices/system/cpu/intel_pstate/no_turbo
   ```

   With turbo off the cores run at the 2.5 GHz base clock, which is what makes runs
   comparable; the absolute numbers are therefore slower than an interactive session.

4. **GUI and toolchain for the time-to-work scenarios** (ADR 0112). The nightly launches
   the real `iridis` binary; the runner user needs GPUI's build and runtime libraries, Xvfb
   if the machine has no logged-in display (the harness starts its own on `:90`–`:119`),
   and one Elixir cell first on `PATH` (without it `ttw.s3`/`ttw.s4` are skipped):

   ```sh
   sudo apt-get install -y xvfb mesa-vulkan-drivers libvulkan1 libxkbcommon-x11-0 \
     fonts-dejavu-core fontconfig clang cmake libfontconfig-dev libfreetype-dev \
     libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev \
     libvulkan-dev libssl-dev libzstd-dev
   ```

   Install the cell the founder uses (asdf/mise or the A-04 matrix's toolchains) into the
   runner's profile and keep Expert's engine cache warm (one interactive `iridis` launch on
   the fixture as `iridis-runner`). Without a GPU, numbers are software-rendered (llvmpipe)
   and must say so in the machine label.

5. **Queueing.** The `bench-wall` and `perf-nightly` jobs share the concurrency group
   `iridis-perf-runner`, so they never overlap each other. Avoid heavy local builds during
   the nightly window (03:30 UTC), or move the cron in `.github/workflows/perf-nightly.yml`.

6. **Enable the jobs.** Repository → Settings → Secrets and variables → Actions → Variables:

   | Variable | Value | Effect |
   |---|---|---|
   | `IRIDIS_PERF_RUNNER` | `true` | `bench-instr` moves to the runner; `bench-wall` and `perf-nightly` start running |
   | `IRIDIS_BENCH_CPUS` | `7` | CPU the wall-clock benchmarks are pinned to |
   | `IRIDIS_PERF_MACHINE` | `founder-linux` | label recorded in result files |

   Then make `bench-instr` and `bench-wall` required checks when the plan allows branch
   protection (ADR 0005). Disable by setting `IRIDIS_PERF_RUNNER` to anything else.

## Running reference measurements on macOS and Windows

```sh
git switch main && git pull
IRIDIS_PERF_MACHINE=founder-macos just perf-e2e      # or founder-windows (PowerShell: $env:IRIDIS_PERF_MACHINE="founder-windows")
```

Close other apps first, plug in the power supply, and on Windows note whether Defender
real-time protection was on. The time-to-work scenarios need an Elixir cell on `PATH` for
`ttw.s3`/`ttw.s4` (otherwise skipped) and open the app window for a few seconds per run:
leave the session unlocked and don't touch the window (details: `perf/README.md`). Commit the new file under `perf/results/<os>/` in a PR.
