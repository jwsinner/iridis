# ide-proc

Owned-process supervision for Iridis: spawn with argument arrays, PTY sessions, whole-tree
stop with bounded escalation, leak checks, priority control, job records and an audit log.
UI-independent; synchronous (no async runtime). Design and tradeoffs:
[ADR 0011](../../docs/adr/0011-process-supervision.md).

## Model

Every spawn creates one **owned tree** (spec §1.3): the root process and all its descendants.

| | Tree is | Graceful stop | Forced stop |
|---|---|---|---|
| Linux, macOS, pipe mode | process group of the root, plus `setsid` descendants | SIGTERM (repeated every 1 s); descendants once the group is gone | SIGKILL to the group, then the descendants |
| Linux, macOS, PTY mode | session of the root (all its process groups), plus `setsid` descendants | SIGHUP + SIGTERM; descendants once the session is gone | SIGKILL to each group, then the descendants |
| Windows, pipe mode | Job Object | CTRL_BREAK (if the IDE has a console) + WM_CLOSE | `TerminateJobObject` |
| Windows, PTY mode | Job Object | close the pseudoconsole (CTRL_CLOSE_EVENT) | `TerminateJobObject` |

`epmd` is never owned: never signalled, never killed, never reported as a leak. Dropping an
`OwnedProcess` or `PtyProcess` that was not stopped force-kills its tree, so nothing outlives
its handle.

**`setsid` descendants (Unix, ADR 0210).** The BEAM starts every port program (Phoenix
watchers, Expert's engine node) through `erl_child_setup`, which calls `setsid`. These
processes are owned: they are found by parent PID while they descend from the tree, and
remembered (PID + start time, a pidfd on Linux) so they stay owned after their parent exits.
`stop`, `wait`, priority changes and `refresh_processes()` remember. `live_processes()` finds
them too but remembers nothing, so poll leaks with `refresh_processes()`. A process that has
finished daemonizing (fork, `setsid`, fork, the middle one exits) is not owned.

**IDE crash (ADR 0211).** Windows: every job has `KILL_ON_JOB_CLOSE`. Linux and macOS: the
first owned spawn starts a reaper, which is this executable started again and entered before
`main` by a constructor in ide-proc, so no hook is needed in your `main`. It shows as
`iridis-reaper` in `ps`. If the IDE dies without stopping its trees (crash, `kill -9`,
`std::process::exit`), the reaper sends SIGTERM, waits up to 1 s, then freezes and kills
what is left, sparing `epmd`, and exits. `ide_proc::crash_cleanup_active()` says whether
this protection is on. Set `IRIDIS_PROC_CRASH_CLEANUP=off` to disable it when debugging.

All blocking calls (`wait`, `stop`, reading output) belong on a background thread; spawning
and signalling are cheap syscalls and fine anywhere.

## IEx in a PTY

A PTY child starts a new session with the PTY as its controlling terminal, every signal
disposition at its default and an empty signal mask, so Ctrl+C works even when the IDE
itself was started with SIGINT ignored (ADR 0411).

```rust,no_run
use std::io::{Read, Write};
use ide_proc::{CommandSpec, PtySize, StopOptions, Supervisor};

let sup = Supervisor::new(); // one per IDE; clones share the audit log

// Argument array, never a shell string. On Windows "iex" resolves to iex.bat on PATH.
let spec = CommandSpec::new("iex")
    .args(["-S", "mix"])
    .cwd("/path/to/project")
    .env("TERM", "xterm-256color") // what the terminal emulator understands
    .env("MIX_ENV", "dev");
let mut session = sup.spawn_pty(&spec, PtySize { rows: 30, cols: 120 })?;

// Output: raw bytes (ANSI included) for the terminal emulator. One reader per PTY.
let mut reader = session.take_reader().expect("first take");
std::thread::spawn(move || {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,         // terminal closed
            Ok(n) => { /* feed &buf[..n] to the emulator */ let _ = n; }
        }
    }
});

// Input: keystrokes and paste. Any number of writers.
let mut input = session.writer()?;
input.write_all(b"Application.started_applications()\r")?;

session.resize(PtySize { rows: 40, cols: 160 })?; // on pane resize
session.interrupt()?;                              // Ctrl+C: BEAM break menu

// Stop: graceful, bounded wait (5 s default), then forced. Run off the UI thread.
let report = session.stop(StopOptions::default())?;
assert!(report.remaining.is_empty()); // leak check after the stop
println!("{:?} in {:?}", report.terminated_by, report.elapsed); // Graceful / Forced / Exited
# Ok::<(), std::io::Error>(())
```

## Pipe-mode job with bounded output

```rust,no_run
use std::time::Duration;
use ide_proc::{CommandSpec, OutputRing, StopOptions, Supervisor};

let sup = Supervisor::new();
let mut job = sup.spawn(&CommandSpec::new("mix").args(["test", "--stale"]).cwd("/proj"))?;
let mut stdout = job.take_stdout().expect("piped by default");

// Keeps the newest 1 MiB; never grows; reads straight into the ring.
let mut ring = OutputRing::new(1 << 20);
while ring.read_from(&mut stdout)? > 0 {
    let view = ring.view();
    if let Some(t) = view.truncated {
        println!("{t}"); // "[... N bytes of earlier output truncated ...]"
    }
    // render view.head then view.tail; remember view.end_offset and use
    // ring.since(offset) next time to get only new bytes
}
let exit = job.wait()?;
println!("exit: {exit:?}");

// Cancel instead: a 2 s grace for a test run.
// job.stop(StopOptions::with_grace(Duration::from_secs(2)))?;
# Ok::<(), std::io::Error>(())
```

## Leak checks, priority, audit

```rust,no_run
use ide_proc::{CommandSpec, Priority, Supervisor};

let sup = Supervisor::new();
let mut expert = sup.spawn(&CommandSpec::new("expert").arg("--stdio"))?;

let alive = expert.live_processes()?;         // owned processes now (epmd excluded)
let spared = expert.never_owned_processes()?; // epmd inside the tree, if any

expert.lower_priority(Priority::Low)?;   // while a user-triggered compile runs
// On Linux without CAP_SYS_NICE this fails with PermissionDenied (ADR 0011, D4).
let _ = expert.restore_priority();

for rec in sup.audit().iter() {          // every spawn attempt, env var names only
    println!("{} {:?} {:?}", rec.run_id, rec.argv, rec.state);
}
assert_eq!(sup.spawn_attempts(), 1);     // C-01: proves an untrusted project spawned nothing
# let _ = (alive, spared);
# Ok::<(), std::io::Error>(())
```

## Platform notes

- **Windows, GUI IDE:** a process without a console cannot send console control events, so
  pipe-mode trees get only WM_CLOSE and usually escalate at once (`graceful_delivered` is
  false). Stop BEAM nodes through the runtime helper first where possible.
- **Windows, epmd:** `erl.exe` starts `epmd.exe` inside the node's job. It is recognized by
  name, spared by `stop`, and the job is released without killing it.
- **Windows, leak checks** check each PID in the job for liveness (an exited process can
  stay listed while a handle is open), and a forced stop waits for the killed processes to
  be gone, since Windows termination is asynchronous.
- **Windows, console host:** a system `conhost.exe` found in a job (possible when the IDE has
  no console to share) is not owned: it never appears in `live_processes`, never keeps a
  tree from reporting `Exited`, and dies with the job.
- **Windows, `cmd /c` scripts:** std quotes an argument that contains `"` as `\"`, which
  `cmd.exe` does not understand. Keep quotes out of a script passed to `cmd /c` (put paths
  on `PATH` or in `cwd`), or run the program directly with an argument array.
- **Windows priority:** children inherit `BELOW_NORMAL`/`IDLE` from the IDE; `restore_priority`
  returns to the class the tree had before `lower_priority`, not necessarily `Normal`.
- **Linux priority:** restoring needs `CAP_SYS_NICE` or `RLIMIT_NICE`; see ADR 0011. Ask
  `ide_proc::priority_restorable()` first instead of learning it from a failed restore
  (C-05 then keeps background work lowered for good; ADR 0171).
- **Linux priority is per thread.** `setpriority(PRIO_PROCESS, pid)` changes only the thread
  whose TID is `pid`, so `lower_priority`/`restore_priority` set every thread listed in
  `/proc/<pid>/task`. Before C-05 a running BEAM kept its schedulers at nice 0 (ADR 0171).
- **Priority reaches `setsid` descendants (Unix).** The BEAM starts every port program
  through `erl_child_setup`, which calls `setsid()` for itself and each program, so Expert's
  engine node and a Phoenix app's watchers are not in the owned tree's group or session.
  `lower_priority`/`restore_priority` also apply to every live descendant (by parent PID)
  that left the tree (never `epmd`); they stay *not owned* (not stopped, not leaks).
  Observed with OTP 29.2 (ADR 0171); a re-parented orphan is not found.
- **macOS priority** is the Darwin background state set from the IDE, read back through
  `proc_pidinfo` (`getpriority(PRIO_DARWIN_PROCESS, pid)` reports the caller's own state).
- **Shells in a PTY** ignore SIGTERM; the session-wide SIGHUP handles them.

## Tests

```sh
cargo test -p ide-proc                       # Unix or Windows stand-ins (sh/cmd, sleep/ping)
. ~/.local/iridis-toolchains/env.sh          # Elixir/OTP on PATH
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-proc --test elixir -- --ignored --nocapture
```

The Phoenix acceptance test also needs `IRIDIS_PHOENIX_FIXTURE` (fixture from A-03).
