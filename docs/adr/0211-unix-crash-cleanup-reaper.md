# 0211 — Owned trees do not outlive an IDE crash on Unix: a reaper process entered before `main`

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the A-07 follow-up, under spec §13.0 · **Tickets:** A-07 · **Closes:** ADR 0004 Gate A gap "Unix owned trees survive an IDE crash"; ADR 0011 consequence (run file, F-phase)

## Context
On Windows every owned tree lives in a Job Object with `KILL_ON_JOB_CLOSE`. When the IDE
exits or is killed, the kernel closes its handles and kills the trees. Unix has no
equivalent: after `kill -9` of the IDE, every tree it started keeps running. That includes
BEAM nodes holding ports and names, and port programs that ignore EOF (ADR 0210). The
decision covers the mechanism on Linux and on macOS, how it is started, and what it costs
per spawn.

## Research
Measured on this machine (Linux 6.8, no root) unless marked otherwise. macOS points are from
documentation and source only: there is no Mac here.
- **`PR_SET_PDEATHSIG`** delivers a signal when the *thread* that forked the child exits,
  not the process (prctl(2)). ide-mix runs jobs on worker threads and ide-lsp on session
  threads, so any of them exiting would kill a healthy tree. It also needs a `pre_exec`
  hook, which takes std's spawn off `posix_spawn` onto `fork`. It applies to the root only,
  so grandchildren and `setsid` descendants survive. Linux only.
- **`PR_SET_CHILD_SUBREAPER`** affects only where orphans go while the subreaper lives.
  When the subreaper itself dies, its orphans move to the next subreaper up or to init.
  It does nothing for a crash (and see ADR 0210).
- **cgroup v2.** A delegated scope costs 5.8 ms (`systemd-run --user --scope`), and
  per-tree operations cost tens of µs (ADR 0210). A scope is *not* stopped when one process
  in it dies, so something still has to write `cgroup.kill` after the IDE dies. A transient
  *service* with `KillMode=control-group` would do it, but only if the IDE itself is
  launched as one (a launcher change), and it would kill `epmd`, which lives in the same
  cgroup. It needs a systemd user manager, and it is Linux only.
- **Run file, reaped at next launch** (ADR 0011's follow-up). Trees keep running until the
  IDE is started again, which may be never, and by then PIDs may have been reused.
- **macOS.** There is no subreaper, no pdeathsig and no cgroup. kqueue `EVFILT_PROC` with
  `NOTE_EXIT` reports another process's exit to any process of the same user. `NOTE_TRACK`
  (follow forks) is not supported by XNU: `filt_procattach` rejects `NOTE_TRACK` with
  `ENOTSUP`. That is from reading the XNU source, not run here. `NOTE_FORK` alone says that
  a watched process forked, but not the child's PID. Continuous tracking with it would mean
  one kqueue registration per owned process, plus a process-table scan after every fork to
  find and register the child. A BEAM compiling a project forks constantly, so that is a
  scan per fork. A crash needs none of it: the reaper scans once, when the IDE dies. Public
  `posix_spawn` attributes have nothing like "kill on parent death"; `POSIX_SPAWN_SETSID`
  and friends only shape the child's session.
- **A watchdog process is the portable answer.** The open question is where its code comes
  from:
  - *`fork` without `exec`* from the IDE. The child inherits every open descriptor, which
    must all be closed, since a leaked pipe end keeps some other child from seeing EOF. It
    also keeps a copy-on-write snapshot of the IDE's memory: every page the IDE writes after
    the fork becomes the watchdog's alone. That is up to the IDE's whole RSS at fork time,
    against a `mem.idle` budget of 150 MiB. After `fork` in a multithreaded process, only
    async-signal-safe calls are allowed.
  - *A separate `iridis-reaper` binary.* It must be shipped and found next to the IDE, and
    cargo does not build a dependency's binary for `cargo run -p ide-ui` or for other
    crates' tests.
  - *Re-executing the IDE's own executable with a hook in `main`.* Every binary that links
    ide-proc would need the call, including tests and examples. Forgetting it in one binary
    means the "watchdog" starts a second copy of that program.
  - *Re-executing the IDE's own executable, entered from a constructor.* An `.init_array`
    entry (ELF) or `__mod_init_func` entry (Mach-O) in ide-proc runs before `main` in every
    binary that links it. It costs one `getenv` there; in a process started as a reaper it
    runs the reaper and calls `_exit`, so `main` never runs. The parent checks that its own
    constructor ran (a flag) before relying on this, which proves the child will run it too.
    This is the technique of the `ctor` crate (MIT/Apache), written here in 15 lines with no
    dependency.
- **Measured for the chosen design** (`docs/perf/a-07-setsid.md`):
  - A tree with a plain group member, a `setsid` grandchild, an "erl_child_setup" with a
    port program ignoring SIGTERM and EOF, a port program already orphaned, a copy of
    `sleep` named `epmd`, and a double-forked daemon. After `kill -9` of the supervising
    process every owned process was gone in 1.025–1.026 s (5 runs), and `epmd` and the
    daemon survived.
  - With a real BEAM (`-sname`, so `epmd -daemon` runs) and a stubborn port program, the
    node, `erl_child_setup` and the port were gone in 1.07 s, and `epmd` kept running.
  - With the reaper disabled (`IRIDIS_PROC_CRASH_CLEANUP=off`), the same test lists all six
    owned processes as survivors.
  - First spawn of the session: 366 µs p50 (206–535, 15 fresh processes) against 162 µs
    before. Later spawns: 142 µs against 140 µs p50. Instructions per spawn: 6,304 →
    5,707.
  - Reaper footprint: RSS 1.9 MB, of which 128 kB is anonymous; PSS 349 kB.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Reaper: this executable re-run with `__IRIDIS_PROC_REAPER_PARENT`, entered from a constructor before `main`; started at the first owned spawn; one 24-byte `send` per register, unregister and tracked escapee; it watches the IDE with a pidfd (Linux) or `NOTE_EXIT` (macOS), with socket EOF and `getppid` as fallbacks** | ≈ +200 µs once per session, about 2 µs per spawn, ~350 kB PSS | Works in every binary that links ide-proc (IDE, tests, examples) with no hook; same code on Linux and macOS | Shows as `iridis-reaper` in `ps`/`top` (Linux `comm`); none at all for untrusted projects (nothing spawned) | Relies on constructor sections, which Rust supports (`#[used]` + `link_section`); if the constructor is not linked, the reaper is simply not started |
| B. Fork without exec | One fork of a large IDE | Async-signal-safe code only; close every inherited fd | — | Retains a snapshot of IDE memory (up to the IDE's RSS) |
| C. Shipped `iridis-reaper` binary | Smallest process | Packaging, path lookup; `cargo test` in other crates has no binary | Clear name | Version skew between IDE and helper |
| D. Re-exec with a hook in `main` | Same as A | Every binary must call it; a forgotten call starts a second IDE | — | — |
| E. `PR_SET_PDEATHSIG` per root | Forces `fork` (no `posix_spawn`) | Kills trees when a spawning thread exits | — | Root only; Linux only |
| F. cgroup v2 / systemd service | Exact on Linux | Launcher change, systemd dependency | — | Kills `epmd`; Linux only |
| G. Run file, reap at next launch | Free | Simple | Trees run until the next launch | PID reuse in between |

## Decision
A, on Linux and macOS. Windows keeps Job Objects (`crash_cleanup_active()` is always true there).

Cleanup when the IDE dies:
1. The reaper scans and selects members with the IDE's own rule (ADR 0210), seeded with
   every registered root and every tracked escapee.
2. SIGTERM to the primary members, then to escaped members once the primary ones are gone,
   for up to 1 s.
3. Then a freeze-and-kill loop: SIGSTOP everything owned, rescan until no new process
   appears (a stopped process cannot fork), then SIGKILL. This is bounded at 2 s.
4. `epmd` and processes that had already daemonized are left alone. The reaper then exits.

A root whose PID now names a process with a different start time is skipped. A root with no
live process keeps its group and session ID, which cannot be reused while they have members.

## Reasoning
1. **Performance.** The per-spawn cost is one non-blocking `send` of 24 bytes, below the
   noise of a 140 µs spawn. The one-time start stays off the IDE's critical path: it happens
   at the first spawn, never at launch, and an untrusted project never spawns at all. The
   reaper sleeps in `poll`/`kevent` and does no periodic work, because the pidfd and
   `NOTE_EXIT` wake it when the IDE dies. B was rejected for memory, E and F because they
   cost on every spawn or depend on the platform.
2. **Developer experience.** No caller changes, and no binary to ship or find. The crash
   behaviour is the same for the IDE, tests and examples, so the crash test exercises the
   production path. There is one implementation for both Unix OSes, and
   `IRIDIS_PROC_CRASH_CLEANUP=off` turns it off for debugging.
3. **UI polish.** A crash no longer leaves nodes holding their names and ports, so the next
   launch can start the project again. The reaper names itself `iridis-reaper` on Linux.

## Consequences
- Every binary that links ide-proc gets one constructor that calls `getenv` before `main`.
- A process that links ide-proc and has spawned something has one extra child,
  `iridis-reaper`. Tests that list their own descendants must expect it. `ide-mix`'s G9
  test spawns nothing, so it never sees one.
- Owned trees also die when the IDE exits through `std::process::exit` without dropping its
  handles: the reaper cannot tell that from a crash, and should not.
- If someone kills the reaper, the next `send` notices (EPIPE), crash cleanup is off for the
  rest of the session, and `crash_cleanup_active()` returns false. It is not restarted:
  doing that safely needs a lock, which this crate avoids.
- Windows, unchanged: with `epmd` in a job (ADR 0011), an IDE crash kills `epmd` through
  `KILL_ON_JOB_CLOSE`. The flag is cleared only in `release`, after a stop. This gap
  predates this ADR and is left as it is.
- **RLIMIT_NICE (ADR 0004 gap, ADR 0171): not touched.** Neither the reaper nor ADR 0210
  makes priority reversible without privilege. Only cgroup `cpu.weight` would, and it was
  rejected here for the reasons above.
- macOS is compile-checked only: `cargo clippy --target aarch64-apple-darwin -p ide-proc
  --all-targets`. The crash test `ide_crash_leaves_no_owned_process` runs in the `cross-os`
  job (macos-15) because it is part of `cargo test --workspace`. The real-BEAM variant needs
  a CI change (ADR 0212, proposed).

## How to overrule
- Turn it off: `IRIDIS_PROC_CRASH_CLEANUP=off`, or remove `reaper::register` from
  `Tree::new` (`crates/ide-proc/src/sys/unix/mod.rs`).
- Ship a separate helper instead: keep `sys/unix/reaper.rs`'s `run`, call it from a `bin`
  target, and point `reaper_exe` at that binary.
