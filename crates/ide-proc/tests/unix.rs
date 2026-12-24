//! Owned-tree tests on Linux and macOS using `sh`, `sleep` and `perl` stand-ins.
#![cfg(unix)]
// HOT-OK: test code, not a hot path.
#![allow(clippy::disallowed_macros, clippy::disallowed_types)]

mod common;

use std::io::{Read, Write};
use std::time::Duration;

use common::{Collector, eventually};
use ide_proc::{
    CommandSpec, ExitInfo, JobState, OutputRing, Priority, PtySize, StdioMode, StopOptions,
    Supervisor, TerminatedBy,
};

const LONG: Duration = Duration::from_secs(10);

fn sh(script: &str) -> CommandSpec {
    CommandSpec::new("/bin/sh").arg("-c").arg(script)
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks existence.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc != 0 {
        return false;
    }
    // A zombie still "exists"; treat it as dead.
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let state = stat
            .rsplit_once(')')
            .and_then(|(_, r)| r.trim_start().chars().next());
        return !matches!(state, Some('Z') | Some('X') | None);
    }
    #[allow(unreachable_code)]
    true
}

#[test]
fn grandchildren_stop_gracefully() {
    let sup = Supervisor::new();
    let mut p = sup.spawn(&sh("sleep 100 & sleep 100 & wait")).unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 3));
    let pids: Vec<u32> = p.live_processes().unwrap().iter().map(|i| i.pid).collect();

    let r = p
        .stop(StopOptions::with_grace(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(r.terminated_by, TerminatedBy::Graceful, "{r:?}");
    assert!(r.graceful_delivered);
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(p.live_processes().unwrap().is_empty());
    for pid in pids {
        assert!(!alive(pid), "pid {pid} survived");
    }
    assert_eq!(r.exit, Some(ExitInfo::Signal(libc::SIGTERM)));
}

#[test]
fn sigterm_ignoring_tree_is_forced() {
    let sup = Supervisor::new();
    // Ignored dispositions survive exec, so both sleeps ignore SIGTERM too.
    let mut p = sup
        .spawn(&sh("trap '' TERM; sleep 100 & sleep 100 & wait"))
        .unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 3));

    let r = p
        .stop(StopOptions::with_grace(Duration::from_millis(300)))
        .unwrap();
    assert_eq!(r.terminated_by, TerminatedBy::Forced, "{r:?}");
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(p.live_processes().unwrap().is_empty());
    assert_eq!(r.exit, Some(ExitInfo::Signal(libc::SIGKILL)));
    assert!(r.elapsed >= Duration::from_millis(300));

    let rec = sup
        .audit()
        .iter()
        .find(|r| r.run_id == p.run_id())
        .cloned()
        .unwrap();
    assert!(matches!(
        rec.state,
        JobState::Finished {
            terminated_by: TerminatedBy::Forced,
            ..
        }
    ));
}

#[test]
fn exited_tree_reports_exited() {
    let sup = Supervisor::new();
    let mut p = sup.spawn(&sh("exit 3")).unwrap();
    assert_eq!(p.wait().unwrap(), ExitInfo::Code(3));
    let r = p.stop(StopOptions::default()).unwrap();
    assert_eq!(r.terminated_by, TerminatedBy::Exited);
    assert_eq!(r.exit, Some(ExitInfo::Code(3)));
}

#[test]
fn root_exit_with_orphaned_grandchild_is_still_owned() {
    let sup = Supervisor::new();
    // The root exits at once; its background grandchild stays in the process group.
    let mut p = sup.spawn(&sh("sleep 100 & exit 0")).unwrap();
    assert_eq!(p.wait().unwrap(), ExitInfo::Code(0));
    assert!(eventually(LONG, || p.live_processes().unwrap().len() == 1));
    let r = p.stop(StopOptions::default()).unwrap();
    assert_eq!(r.terminated_by, TerminatedBy::Graceful);
    assert!(p.live_processes().unwrap().is_empty());
}

#[test]
fn daemonizing_grandchild_is_not_owned() {
    // Stand-in for `epmd -daemon` or any daemon(3): fork, setsid, fork again, and the
    // intermediate exits, so the daemon has no owned ancestor left. It writes its PID only
    // once it has been re-parented, so the tree is never seen mid-daemonization.
    let dir = tempdir("daemon");
    let pidfile = dir.join("pid");
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&sh(&format!("{} & wait", daemon_cmd(&pidfile))))
        .unwrap();
    let daemon = read_pid(&pidfile);
    let _cleanup = KillOnDrop(vec![daemon]);
    assert!(alive(daemon));
    assert!(p.live_processes().unwrap().iter().all(|i| i.pid != daemon));

    let r = p.stop(StopOptions::default()).unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(alive(daemon), "the detached process must not be killed");
}

/// A process that daemonizes like daemon(3) and writes its PID to `pidfile` once its
/// parent has exited.
fn daemon_cmd(pidfile: &std::path::Path) -> String {
    format!(
        "perl -MPOSIX -e 'fork and exit; POSIX::setsid() or die; my $mid = $$; \
         exit if fork; select(undef, undef, undef, 0.01) while getppid() == $mid; \
         open(F, \">{}\"); print F $$; close F; exec \"sleep\", \"100\"'",
        pidfile.display()
    )
}

#[test]
fn setsid_child_is_owned_and_stopped() {
    // Stand-in for `erl_child_setup`: a child that calls setsid() but stays a child.
    let dir = tempdir("setsid-owned");
    let pidfile = dir.join("pid");
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&sh(&format!("{} & wait", setsid_child_cmd(&pidfile))))
        .unwrap();
    let child = read_pid(&pidfile);
    let _cleanup = KillOnDrop(vec![child]);
    assert!(
        p.live_processes().unwrap().iter().any(|i| i.pid == child),
        "a setsid descendant is owned (spec §1.3: port programs are owned)"
    );
    let r = p
        .stop(StopOptions::with_grace(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(r.terminated_by, TerminatedBy::Graceful, "{r:?}");
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(!alive(child), "the setsid child survived the stop");
}

/// `perl` calls setsid() (it is not a group leader: `sh -c` has no job control), writes
/// its PID and becomes `sleep 100`, still a child of the root `sh`.
fn setsid_child_cmd(pidfile: &std::path::Path) -> String {
    format!(
        "perl -MPOSIX -e 'POSIX::setsid() or die; open(F, \">{}\"); print F $$; close F; \
         exec \"sleep\", \"100\"'",
        pidfile.display()
    )
}

/// Models a BEAM port program that ignores its stdin closing, the case ADR 0171 found: the
/// root's group holds `sleep` (the "VM"), whose stdout is the stdin of a setsid'ed `perl`
/// (the "erl_child_setup"), which exits on EOF. Its child (the "port program") calls setsid
/// too and ignores SIGTERM, SIGHUP and EOF. Once the VM dies the port program is
/// re-parented and no longer descends from the tree: the stop must still find and kill it.
#[test]
fn orphaned_port_program_ignoring_eof_is_stopped() {
    let dir = tempdir("orphan-port");
    let (mid, port) = (dir.join("mid"), dir.join("port"));
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&sh(&format!("{} & wait", attached_port_cmd(&mid, &port))))
        .unwrap();
    let (mid, port) = (read_pid(&mid), read_pid(&port));
    let _cleanup = KillOnDrop(vec![mid, port]);
    let live: Vec<u32> = p.live_processes().unwrap().iter().map(|i| i.pid).collect();
    assert!(live.contains(&mid) && live.contains(&port), "{live:?}");

    let r = p
        .stop(StopOptions::with_grace(Duration::from_millis(500)))
        .unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert_eq!(r.terminated_by, TerminatedBy::Forced, "{r:?}");
    assert!(!alive(mid), "the erl_child_setup stand-in survived");
    assert!(!alive(port), "the port program survived the stop");
    assert!(p.live_processes().unwrap().is_empty());
}

/// See `orphaned_port_program_ignoring_eof_is_stopped`. `mid` and `port` get the PIDs.
fn attached_port_cmd(mid: &std::path::Path, port: &std::path::Path) -> String {
    format!(
        "sleep 100 | perl -MPOSIX -e 'POSIX::setsid() or die; my $c = fork; \
         if ($c == 0) {{ {port} }} \
         open(F, \">{mid}\"); print F $$; close F; 1 while <STDIN>; exit 0'",
        port = port_program(port),
        mid = mid.display(),
    )
}

/// Perl for a port program: setsid, ignore SIGTERM and SIGHUP, record the PID in `pidfile`
/// and become `sleep 100` (which never reads stdin, so it ignores \OF too).
fn port_program(pidfile: &std::path::Path) -> String {
    format!(
        "POSIX::setsid(); $SIG{{TERM}} = $SIG{{HUP}} = \"IGNORE\"; \
         open(F, \">{}\"); print F $$; close F; exec \"sleep\", \"100\"",
        pidfile.display()
    )
}

/// Like `attached_port_cmd`, but the "erl_child_setup" exits as soon as `go` exists, so the
/// port program is re-parented while the tree still runs.
fn orphaning_port_cmd(
    mid: &std::path::Path,
    port: &std::path::Path,
    go: &std::path::Path,
) -> String {
    format!(
        "perl -MPOSIX -e 'POSIX::setsid() or die; my $c = fork; \
         if ($c == 0) {{ {port} }} \
         open(F, \">{mid}\"); print F $$; close F; \
         select(undef, undef, undef, 0.01) until -e \"{go}\"; exit 0'",
        port = port_program(port),
        mid = mid.display(),
        go = go.display(),
    )
}

/// Waits for `pidfile` to hold a PID and returns it.
fn read_pid(pidfile: &std::path::Path) -> u32 {
    let mut pid = None;
    assert!(
        eventually(LONG, || {
            pid = std::fs::read_to_string(pidfile)
                .ok()
                .and_then(|s| s.trim().parse().ok());
            pid.is_some()
        }),
        "no PID in {}",
        pidfile.display()
    );
    pid.unwrap()
}

/// Test cleanup that runs even when an assertion fails: SIGKILL to processes this test
/// started that ide-proc is not expected to stop (or that a failing stop left behind).
struct KillOnDrop(Vec<u32>);

/// Like `KillOnDrop` for the process group led by this test's tree root.
struct KillGroupOnDrop(u32);

impl Drop for KillGroupOnDrop {
    fn drop(&mut self) {
        // SAFETY: plain syscall on the group of a tree this test started; ESRCH if gone.
        unsafe { libc::killpg(self.0 as libc::pid_t, libc::SIGKILL) };
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for &pid in &self.0 {
            if alive(pid) {
                // SAFETY: plain syscall on a PID this test started and still sees alive.
                unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            }
        }
    }
}

#[test]
fn epmd_named_process_in_tree_is_spared() {
    // An `epmd` that did not daemonize sits inside the process group: it must be excluded
    // from leak checks and survive the stop, while its group mates are killed.
    //
    // The stand-in is a copy of `sleep` named `epmd`, and the copy is made by `cp` inside
    // the tree, not by this process. Writing it here (`std::fs::copy`) raced with the other
    // tests: a test thread that forks while the copy's write descriptor is open hands that
    // descriptor to its child until the child execs (close-on-exec only acts at exec), and
    // exec'ing a file someone still has open for writing fails with ETXTBSY. Under load the
    // window between fork and exec is long enough to hit: `sh` printed "Text file busy",
    // the stand-in never started and the wait below timed out (4 of 120 stressed runs).
    // `sh` waits for `cp` to exit before it execs the copy, so no writer can be left.
    let dir = tempdir("epmd");
    let epmd = dir.join("epmd");
    let script = format!(
        "cp '{}' '{}' || exit 97; '{}' 100 & sleep 100 & wait",
        which("sleep").display(),
        epmd.display(),
        epmd.display()
    );
    let sup = Supervisor::new();
    let mut p = sup.spawn(&sh(&script)).unwrap();
    let ready = eventually(LONG, || {
        p.never_owned_processes().unwrap().len() == 1 && p.live_processes().unwrap().len() == 2
    });
    if !ready {
        let (live, spared) = (p.live_processes(), p.never_owned_processes());
        let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
        let mut err = String::new();
        let _ = p.take_stderr().unwrap().read_to_string(&mut err);
        panic!("tree never settled: live {live:?}, never owned {spared:?}, stderr {err:?}");
    }
    let epmd_pid = p.never_owned_processes().unwrap()[0].pid;
    assert!(p.live_processes().unwrap().iter().all(|i| i.name != "epmd"));

    let r = p
        .stop(StopOptions::with_grace(Duration::from_secs(5)))
        .unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert_eq!(r.spared.len(), 1, "{r:?}");
    assert_eq!(r.terminated_by, TerminatedBy::Graceful);
    assert!(alive(epmd_pid), "epmd must never be killed");
    // SAFETY: test cleanup of our own stand-in.
    unsafe { libc::kill(epmd_pid as libc::pid_t, libc::SIGKILL) };
}

#[test]
fn drop_kills_the_tree() {
    let sup = Supervisor::new();
    let p = sup.spawn(&sh("sleep 100 & sleep 100 & wait")).unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 3));
    let pids: Vec<u32> = p.live_processes().unwrap().iter().map(|i| i.pid).collect();
    let run = p.run_id();
    drop(p);
    for pid in pids {
        assert!(eventually(LONG, || !alive(pid)), "pid {pid} survived drop");
    }
    let rec = sup
        .audit()
        .iter()
        .find(|r| r.run_id == run)
        .cloned()
        .unwrap();
    assert!(matches!(
        rec.state,
        JobState::Finished {
            terminated_by: TerminatedBy::Forced,
            ..
        }
    ));
}

#[test]
fn audit_records_argv_cwd_and_env_names_only() {
    let sup = Supervisor::new();
    let spec = CommandSpec::new("/bin/sh")
        .args(["-c", "echo $SECRET_TOKEN"])
        .cwd("/")
        .env("SECRET_TOKEN", "hunter2")
        .env_remove("HOME");
    let mut p = sup.spawn(&spec).unwrap();
    let mut out = String::new();
    p.take_stdout().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(out.trim(), "hunter2");
    p.wait().unwrap();

    let failed = sup.spawn(&CommandSpec::new("/nonexistent/iridis-test-binary"));
    assert!(failed.is_err());

    let audit = sup.audit();
    assert_eq!(audit.total_spawn_attempts(), 2);
    let recs = audit.records();
    assert_eq!(recs.len(), 2);
    let r = &recs[0];
    assert_eq!(r.argv, ["/bin/sh", "-c", "echo $SECRET_TOKEN"]);
    assert_eq!(r.cwd.as_deref(), Some(std::path::Path::new("/")));
    assert_eq!(r.env_names, ["HOME", "SECRET_TOKEN"]);
    assert!(
        !format!("{r:?}").contains("hunter2"),
        "env values must never be recorded"
    );
    assert!(matches!(
        r.state,
        JobState::Finished {
            exit: Some(ExitInfo::Code(0)),
            terminated_by: TerminatedBy::Exited,
            ..
        }
    ));
    assert!(matches!(
        recs[1].state,
        JobState::FailedToSpawn(std::io::ErrorKind::NotFound)
    ));
    assert!(recs[1].pid.is_none());
}

#[test]
fn audit_ring_is_bounded() {
    let sup = Supervisor::with_audit_capacity(2);
    for _ in 0..3 {
        sup.spawn(&sh("true")).unwrap().wait().unwrap();
    }
    let a = sup.audit();
    assert_eq!(a.records().len(), 2);
    assert_eq!(a.total_spawn_attempts(), 3);
}

#[test]
fn output_capture_is_bounded_with_marker() {
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(
            &sh("i=0; while [ $i -lt 2000 ]; do echo line$i; i=$((i+1)); done")
                .stderr(StdioMode::Null),
        )
        .unwrap();
    let mut out = p.take_stdout().unwrap();
    let mut ring = OutputRing::new(1024);
    while ring.read_from(&mut out).unwrap() > 0 {}
    p.wait().unwrap();
    assert_eq!(ring.len(), 1024);
    let v = ring.view();
    let t = v.truncated.expect("truncation must be visible");
    assert_eq!(t.dropped_bytes + 1024, ring.total_written());
    let mut text = v.head.to_vec();
    text.extend_from_slice(v.tail);
    assert!(String::from_utf8_lossy(&text).ends_with("line1999\n"));
}

#[test]
fn pty_echo_resize_and_interrupt() {
    let sup = Supervisor::new();
    let spec = CommandSpec::new("/bin/sh")
        .env("PS1", "$ ")
        .env("TERM", "xterm-256color");
    let mut pty = sup
        .spawn_pty(&spec, PtySize { rows: 24, cols: 80 })
        .unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    assert!(pty.take_reader().is_none());
    let mut w = pty.writer().unwrap();

    w.write_all(b"echo hello-$((1+1))\n").unwrap();
    let at = out.wait_for("hello-2", LONG);

    pty.resize(PtySize {
        rows: 40,
        cols: 120,
    })
    .unwrap();
    w.write_all(b"stty size\n").unwrap();
    let at = out.wait_for_from(at, "40 120", LONG);

    // Ctrl+C reaches the foreground job; the shell survives and keeps working.
    w.write_all(b"sleep 100; echo sleep-exited-$?\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    pty.interrupt().unwrap();
    w.write_all(b"echo after-$((2+3))\n").unwrap();
    out.wait_for_from(at, "after-5", LONG);

    let r = pty
        .stop(StopOptions::with_grace(Duration::from_secs(5)))
        .unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert_ne!(r.terminated_by, TerminatedBy::Exited);
    assert!(sup.audit().records()[0].pty);
}

#[test]
fn pty_interrupt_ends_sleep() {
    let sup = Supervisor::new();
    let mut pty = sup
        .spawn_pty(&CommandSpec::new("sleep").arg("100"), PtySize::default())
        .unwrap();
    let _out = Collector::new(pty.take_reader().unwrap());
    std::thread::sleep(Duration::from_millis(200));
    pty.interrupt().unwrap();
    let exit = pty.process_mut().wait_timeout(LONG).unwrap();
    assert_eq!(exit, Some(ExitInfo::Signal(libc::SIGINT)));
    let r = pty.stop(StopOptions::default()).unwrap();
    assert_eq!(r.terminated_by, TerminatedBy::Exited);
}

#[test]
fn pty_shell_with_job_control_is_fully_stopped() {
    // An interactive shell ignores SIGTERM and puts jobs in their own process groups:
    // the session-wide stop must still catch them all.
    let sup = Supervisor::new();
    let spec = CommandSpec::new("/bin/sh").arg("-i").env("PS1", "$ ");
    let mut pty = sup.spawn_pty(&spec, PtySize::default()).unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    let mut w = pty.writer().unwrap();
    w.write_all(b"set -m; sleep 100 & sleep 100 & echo jobs-started\n")
        .unwrap();
    out.wait_for("jobs-started", LONG);
    assert!(eventually(LONG, || pty
        .process()
        .live_processes()
        .unwrap()
        .len()
        >= 3));
    let r = pty
        .stop(StopOptions::with_grace(Duration::from_secs(2)))
        .unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(pty.process().live_processes().unwrap().is_empty());
}

/// Refresh Project asks first only while a terminal runs a command (ADR 1230): an idle
/// shell's prompt is not one, a foreground `sleep` is, and after Ctrl+C the shell is idle
/// again. A session whose root is the program itself is never "running a command".
#[test]
fn pty_says_when_its_shell_runs_a_command() {
    let sup = Supervisor::new();
    let spec = CommandSpec::new("/bin/sh").arg("-i").env("PS1", "$ ");
    let mut pty = sup.spawn_pty(&spec, PtySize::default()).unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    let mut w = pty.writer().unwrap();
    w.write_all(b"echo shell-up\n").unwrap();
    let at = out.wait_for("shell-up", LONG);
    assert!(eventually(LONG, || !pty.runs_a_command().unwrap()));
    w.write_all(b"sleep 100\n").unwrap();
    assert!(eventually(LONG, || pty.runs_a_command().unwrap()));
    pty.interrupt().unwrap();
    w.write_all(b"echo idle-$((1+2))\n").unwrap();
    out.wait_for_from(at, "idle-3", LONG);
    assert!(eventually(LONG, || !pty.runs_a_command().unwrap()));
    pty.stop(StopOptions::with_grace(Duration::from_secs(2)))
        .unwrap();

    let mut bare = sup
        .spawn_pty(&CommandSpec::new("sleep").arg("100"), PtySize::default())
        .unwrap();
    let _out = Collector::new(bare.take_reader().unwrap());
    std::thread::sleep(Duration::from_millis(200));
    assert!(!bare.runs_a_command().unwrap());
    bare.stop(StopOptions::default()).unwrap();
}

/// The ways a shell runs a command with its prompt in the foreground (ADR 1251): a
/// background job, a command `exec`ed in place of the shell, and a command of a shell with
/// job control off. Each counts as running one; before, all three read as idle and leaving
/// the folder ended them without asking.
#[test]
fn pty_counts_background_exec_and_no_job_control_commands() {
    let sup = Supervisor::new();
    let mut missed = Vec::new();
    for (case, line) in [
        ("background job", "sleep 100 &\n"),
        ("exec", "exec sleep 100\n"),
        ("no job control", "set +m; sleep 100\n"),
    ] {
        let spec = CommandSpec::new("/bin/sh").arg("-i").env("PS1", "$ ");
        let mut pty = sup.spawn_pty(&spec, PtySize::default()).unwrap();
        let mut out = Collector::new(pty.take_reader().unwrap());
        let mut w = pty.writer().unwrap();
        w.write_all(b"echo shell-up\n").unwrap();
        out.wait_for("shell-up", LONG);
        assert!(
            eventually(LONG, || !pty.runs_a_command().unwrap()),
            "{case}: the idle shell"
        );
        w.write_all(line.as_bytes()).unwrap();
        if !eventually(Duration::from_secs(3), || pty.runs_a_command().unwrap()) {
            missed.push(case);
        }
        let t0 = std::time::Instant::now();
        let busy = pty.runs_a_command().unwrap();
        println!("{case}: busy {busy} in {:?}", t0.elapsed());
        pty.stop(StopOptions::with_grace(Duration::from_secs(2)))
            .unwrap();
    }
    assert!(
        missed.is_empty(),
        "not counted as running a command: {missed:?}"
    );
}

/// A shell started through a Nix-style wrapper (`makeWrapper`: the `sh` on the path is a
/// script that `exec`s `.sh-wrapped`) is not running a command at its prompt (ADR 1284);
/// a command `exec`ed in its place still is. Before, the wrapped name read as an `exec`ed
/// program, and every quit asked about an idle terminal.
#[test]
fn pty_a_wrapped_shell_at_its_prompt_is_idle() {
    let dir = std::env::temp_dir().join(format!("ide-proc-wrapped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink("/bin/sh", dir.join(".sh-wrapped")).unwrap();
    let wrapper = dir.join("sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexec {} \"$@\"\n",
            dir.join(".sh-wrapped").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &wrapper,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let sup = Supervisor::new();
    let spec = CommandSpec::new(wrapper.to_str().unwrap())
        .arg("-i")
        .env("PS1", "$ ");
    let mut pty = sup.spawn_pty(&spec, PtySize::default()).unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    let mut w = pty.writer().unwrap();
    w.write_all(b"echo shell-up\n").unwrap();
    out.wait_for("shell-up", LONG);
    let idle = eventually(LONG, || !pty.runs_a_command().unwrap());
    w.write_all(b"exec sleep 100\n").unwrap();
    let exec = eventually(Duration::from_secs(3), || pty.runs_a_command().unwrap());
    pty.stop(StopOptions::with_grace(Duration::from_secs(2)))
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        idle,
        "the wrapped shell at its prompt counted as running a command"
    );
    assert!(exec, "exec sleep in the wrapped shell was not counted");
}

/// Child half of `pty_ctrl_c_works_when_ide_ignores_sigint`: runs with SIGINT ignored, as
/// an IDE started by `nohup` or `cmd &` from a script does, and checks that Ctrl+C still
/// ends `sleep` in a PTY shell and a bare PTY `sleep`. Does nothing unless started by that
/// test.
#[test]
#[ignore = "helper process for pty_ctrl_c_works_when_ide_ignores_sigint"]
fn sigint_ignored_helper() {
    if std::env::var_os("IRIDIS_PROC_SIGINT_HELPER").is_none() {
        return;
    }
    // SAFETY: querying the disposition only.
    let ignored = unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old);
        old.sa_sigaction == libc::SIG_IGN
    };
    assert!(ignored, "helper should start with SIGINT ignored");
    let sup = Supervisor::new();

    // A shell: Ctrl+C ends the foreground `sleep` and the prompt takes the next line long
    // before the sleep would have finished.
    let spec = CommandSpec::new("/bin/sh").arg("-i").env("PS1", "$ ");
    let mut pty = sup.spawn_pty(&spec, PtySize::default()).unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    let mut w = pty.writer().unwrap();
    w.write_all(b"echo sleep-starting; sleep 60\n").unwrap();
    out.wait_for("sleep-starting", LONG);
    std::thread::sleep(Duration::from_millis(300));
    let t0 = std::time::Instant::now();
    pty.interrupt().unwrap();
    w.write_all(b"echo after-$((40+2))\n").unwrap();
    out.wait_for("after-42", LONG);
    assert!(t0.elapsed() < LONG, "Ctrl+C did not end sleep");
    pty.stop(StopOptions::with_grace(Duration::from_secs(2)))
        .unwrap();

    // A bare program as the session leader.
    let mut pty = sup
        .spawn_pty(&CommandSpec::new("sleep").arg("60"), PtySize::default())
        .unwrap();
    let _out = Collector::new(pty.take_reader().unwrap());
    std::thread::sleep(Duration::from_millis(200));
    pty.interrupt().unwrap();
    let exit = pty.process_mut().wait_timeout(LONG).unwrap();
    assert_eq!(exit, Some(ExitInfo::Signal(libc::SIGINT)));
    pty.stop(StopOptions::default()).unwrap();
}

/// A PTY child must not inherit an ignored SIGINT from the IDE (signal dispositions set to
/// SIG_IGN survive exec): the helper runs with SIGINT ignored and Ctrl+C must still work.
#[test]
fn pty_ctrl_c_works_when_ide_ignores_sigint() {
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "sigint_ignored_helper",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ])
    .env("IRIDIS_PROC_SIGINT_HELPER", "1");
    // SAFETY: signal is async-signal-safe; the disposition survives exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            Ok(())
        });
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "helper failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("1 passed"),
        "helper did not run: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn priority_lowered_and_restored() {
    let sup = Supervisor::new();
    let mut p = sup.spawn(&sh("sleep 100 & wait")).unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 2));
    assert_eq!(p.priority().unwrap(), Priority::Normal);

    p.lower_priority(Priority::Low).unwrap();
    assert_eq!(
        p.priority().unwrap(),
        Priority::Low,
        "root {} reads {}; members {:?}",
        p.pid(),
        os_priority(p.pid()),
        p.live_processes()
            .unwrap()
            .iter()
            .map(|i| (i.pid, i.name.clone(), os_priority(i.pid)))
            .collect::<Vec<_>>()
    );
    for i in p.live_processes().unwrap() {
        assert_ne!(os_priority(i.pid), 0, "{i:?} not lowered");
    }
    #[cfg(target_os = "linux")]
    assert_eq!(os_priority(p.pid()), 10);

    match p.restore_priority() {
        Ok(()) => {
            assert!(
                ide_proc::priority_restorable(),
                "restore worked unannounced"
            );
            assert_eq!(p.priority().unwrap(), Priority::Normal);
            assert_eq!(os_priority(p.pid()), 0);
        }
        Err(e) => {
            assert!(
                !ide_proc::priority_restorable(),
                "announced restore failed: {e}"
            );
            restore_refused(&p, &e);
        }
    }
    p.stop(StopOptions::default()).unwrap();
}

#[test]
fn priority_reaches_descendants_that_left_the_session() {
    // Stand-in for the BEAM's erl_child_setup: a child that calls setsid() but stays a
    // child (no double fork), like Expert's engine node under the manager node.
    let dir = tempdir("setsid-child");
    let pidfile = dir.join("pid");
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&sh(&format!("{} & wait", setsid_child_cmd(&pidfile))))
        .unwrap();
    let child = read_pid(&pidfile);
    let _cleanup = KillOnDrop(vec![child]);
    // Owned although it left the group and session, and its priority follows the tree's.
    assert!(p.live_processes().unwrap().iter().any(|i| i.pid == child));
    let before = os_priority(child);
    p.lower_priority(Priority::Low).unwrap();
    assert_ne!(
        os_priority(child),
        before,
        "the setsid child was not lowered"
    );
    #[cfg(target_os = "linux")]
    assert_eq!(os_priority(child), 10);
    let restored = p.restore_priority();
    if restored.is_ok() {
        assert_eq!(os_priority(child), before);
    }
    let r = p.stop(StopOptions::default()).unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(!alive(child));
}

/// The processes of the crash scenario, by role; each records its PID in `<dir>/<role>`.
const CRASH_OWNED: &[&str] = &["root", "group", "setsid", "mid1", "port1", "port2"];
const CRASH_SPARED: &[&str] = &["epmd", "daemon"];

/// Child half of `ide_crash_leaves_no_owned_process`: plays the IDE. Supervises one tree
/// holding a plain group member, a setsid grandchild, an "erl_child_setup" with a port
/// program that ignores SIGTERM and EOF, a second port program already re-parented (its
/// "erl_child_setup" exited after a leak check had seen it), an `epmd` and a daemon. Then
/// it waits to be killed. Does nothing unless started by that test.
#[test]
#[ignore = "helper process for ide_crash_leaves_no_owned_process"]
fn crash_supervisor_helper() {
    let Some(dir) = std::env::var_os("IRIDIS_PROC_CRASH_HELPER") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let f = |role: &str| dir.join(role);
    let script = format!(
        "echo $$ > '{root}'; sleep 100 & echo $! > '{group}'; {setsid} & {attached} & \
         {orphaning} & cp '{sleep}' '{epmd_exe}' || exit 97; '{epmd_exe}' 100 & \
         echo $! > '{epmd}'; {daemon} & wait",
        root = f("root").display(),
        group = f("group").display(),
        setsid = setsid_child_cmd(&f("setsid")),
        attached = attached_port_cmd(&f("mid1"), &f("port1")),
        orphaning = orphaning_port_cmd(&f("mid2"), &f("port2"), &f("go")),
        sleep = which("sleep").display(),
        epmd_exe = f("bin/epmd").display(),
        epmd = f("epmd").display(),
        daemon = daemon_cmd(&f("daemon")),
    );
    std::fs::create_dir_all(f("bin")).unwrap();
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&sh(&script).stdout(StdioMode::Null).stderr(StdioMode::Null))
        .unwrap();
    let all: Vec<&str> = CRASH_OWNED.iter().chain(CRASH_SPARED).copied().collect();
    for role in all.iter().chain(&["mid2"]) {
        read_pid(&f(role));
    }
    // A leak check while mid2 still runs remembers port2; then mid2 exits.
    p.refresh_processes().unwrap();
    let mid2 = read_pid(&f("mid2"));
    std::fs::write(f("go"), "").unwrap();
    assert!(eventually(LONG, || !alive(mid2)), "mid2 did not exit");
    std::fs::write(f("ready"), format!("{}", ide_proc::crash_cleanup_active())).unwrap();
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Gate A gap (ADR 0004, ADR 0211): kill -9 of the supervising process must not leak owned
/// processes, `setsid` descendants and port programs included; `epmd` and daemons are
/// spared as in a normal stop.
#[test]
fn ide_crash_leaves_no_owned_process() {
    let dir = tempdir("crash");
    let mut helper = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_supervisor_helper",
            "--ignored",
            "--nocapture",
        ])
        .env("IRIDIS_PROC_CRASH_HELPER", &dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let helper_pid = helper.id();
    let mut cleanup = KillOnDrop(vec![helper_pid]);
    let ready = dir.join("ready");
    let started = eventually(Duration::from_secs(30), || {
        std::fs::read_to_string(&ready).is_ok_and(|s| !s.is_empty())
    });
    if !started {
        let _ = helper.kill();
        let _ = helper.wait();
        panic!("crash helper never got ready");
    }
    let pids = |roles: &[&str]| -> Vec<(String, u32)> {
        roles
            .iter()
            .map(|r| (r.to_string(), read_pid(&dir.join(r))))
            .collect()
    };
    let (owned, spared) = (pids(CRASH_OWNED), pids(CRASH_SPARED));
    // The root's group also holds processes that record no PID (the pipeline's `sleep`).
    let _group = KillGroupOnDrop(owned[0].1);
    let reaper = children_named(helper_pid, "iridis-reaper");
    cleanup.0.extend(
        owned
            .iter()
            .chain(&spared)
            .map(|(_, p)| *p)
            .chain(reaper.iter().copied()),
    );
    assert_eq!(
        std::fs::read_to_string(&ready).unwrap(),
        "true",
        "reaper not active"
    );
    #[cfg(target_os = "linux")]
    assert_eq!(reaper.len(), 1, "expected one reaper child of the helper");
    for (role, pid) in owned.iter().chain(&spared) {
        assert!(alive(*pid), "{role} ({pid}) not running before the crash");
    }

    let t0 = std::time::Instant::now();
    helper.kill().unwrap(); // SIGKILL
    helper.wait().unwrap();
    let gone = eventually(Duration::from_secs(10), || {
        owned.iter().all(|(_, pid)| !alive(*pid))
    });
    let elapsed = t0.elapsed();
    let left: Vec<_> = owned.iter().filter(|(_, pid)| alive(*pid)).collect();
    assert!(gone, "owned processes survived the IDE crash: {left:?}");
    eprintln!("note: owned tree gone {elapsed:?} after kill -9 of the supervisor");
    for (role, pid) in &spared {
        assert!(alive(*pid), "{role} ({pid}) must survive the IDE crash");
    }
    for pid in reaper {
        assert!(
            eventually(LONG, || !alive(pid)),
            "the reaper ({pid}) did not exit after cleaning up"
        );
    }
}

/// Live children of `parent` whose short name is `name` (Linux `/proc`; empty elsewhere).
fn children_named(parent: u32, name: &str) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        let mut out = Vec::new();
        for e in std::fs::read_dir("/proc").unwrap().flatten() {
            let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
                continue;
            };
            let Some((head, rest)) = stat.rsplit_once(')') else {
                continue;
            };
            let comm = head.split_once('(').map_or("", |(_, c)| c);
            let ppid: Option<u32> = rest.split_whitespace().nth(1).and_then(|v| v.parse().ok());
            if comm == name && ppid == Some(parent) {
                out.extend(e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()));
            }
        }
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (parent, name);
        Vec::new()
    }
}

/// Linux without CAP_SYS_NICE: refusing the restore is only acceptable if RLIMIT_NICE
/// forbids lowering nice.
#[cfg(target_os = "linux")]
fn restore_refused(p: &ide_proc::OwnedProcess, e: &std::io::Error) {
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: valid out-pointer.
    unsafe { libc::getrlimit(libc::RLIMIT_NICE, &mut lim) };
    assert!(
        lim.rlim_cur < 20,
        "restore failed although RLIMIT_NICE allows it: {e}"
    );
    eprintln!(
        "note: priority restore not permitted here (RLIMIT_NICE={})",
        lim.rlim_cur
    );
    assert_eq!(
        os_priority(p.pid()),
        10,
        "a failed restore leaves the tree lowered"
    );
}

#[cfg(not(target_os = "linux"))]
fn restore_refused(_: &ide_proc::OwnedProcess, e: &std::io::Error) {
    panic!("priority restore must work on this OS: {e}");
}

/// Priority as the OS reports it: nice on Linux.
#[cfg(not(target_os = "macos"))]
fn os_priority(pid: u32) -> i32 {
    // SAFETY: plain syscall.
    unsafe { libc::getpriority(libc::PRIO_PROCESS as _, pid as libc::id_t) }
}

/// Priority as the OS reports it on macOS: the externally set Darwin background flag
/// (`PROC_FLAG_EXT_DARWINBG`) from `proc_pidinfo`, or 0. Not
/// `getpriority(PRIO_DARWIN_PROCESS, pid)`: XNU answers that with the caller's own state.
#[cfg(target_os = "macos")]
fn os_priority(pid: u32) -> i32 {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a properly sized, writable proc_bsdinfo.
    let got = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    assert_eq!(got, size, "proc_pidinfo({pid}) failed");
    // SAFETY: fully written (checked size above).
    let flags = unsafe { info.assume_init() }.pbi_flags;
    (flags & 0x10000) as i32
}

fn which(prog: &str) -> std::path::PathBuf {
    for dir in std::env::var("PATH").unwrap().split(':') {
        let p = std::path::Path::new(dir).join(prog);
        if p.is_file() {
            return p;
        }
    }
    panic!("{prog} not on PATH");
}

fn tempdir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("ide-proc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Child half of `priority_reaches_every_thread`: holds four extra threads for a while.
/// Does nothing unless started by that test.
#[test]
#[ignore = "helper process for priority_reaches_every_thread"]
fn threaded_helper() {
    if std::env::var_os("IRIDIS_PROC_THREADED_HELPER").is_none() {
        return;
    }
    let ts: Vec<_> = (0..4)
        .map(|_| std::thread::spawn(|| std::thread::sleep(Duration::from_secs(30))))
        .collect();
    for t in ts {
        let _ = t.join();
    }
}

/// Linux nice is per thread: lowering a running multithreaded process (a BEAM with its
/// schedulers) must reach every thread, not only the one whose TID is the PID.
#[cfg(target_os = "linux")]
#[test]
fn priority_reaches_every_thread() {
    let nices = |pid: u32| -> Vec<i32> {
        std::fs::read_dir(format!("/proc/{pid}/task"))
            .unwrap()
            .flatten()
            .filter_map(|t| std::fs::read_to_string(t.path().join("stat")).ok())
            .map(|s| {
                let rest = s.rsplit_once(')').unwrap().1;
                // Field 19 (nice) is the 17th after the command name.
                rest.split_whitespace().nth(16).unwrap().parse().unwrap()
            })
            .collect()
    };
    let exe = std::env::current_exe().unwrap();
    let spec = CommandSpec::new(exe)
        .args(["--exact", "threaded_helper", "--ignored", "--nocapture"])
        .env("IRIDIS_PROC_THREADED_HELPER", "1");
    let sup = Supervisor::new();
    let mut p = sup.spawn(&spec).unwrap();
    let pid = p.pid();
    // libtest's runner thread plus the helper's four.
    assert!(
        eventually(LONG, || nices(pid).len() >= 6),
        "threads: {:?}",
        nices(pid)
    );
    assert!(nices(pid).iter().all(|n| *n == 0), "{:?}", nices(pid));
    p.lower_priority(Priority::Low).unwrap();
    let after = nices(pid);
    assert!(after.iter().all(|n| *n == 10), "per-thread nice {after:?}");
    p.stop(StopOptions::default()).unwrap();
}

/// ZED-19: a program that crashes in a terminal ends and says how: the exit is the signal.
/// The bound is the core-dump handler's, not Iridis's: with a piped `core_pattern`
/// (Ubuntu's apport, systemd-coredump) the kernel keeps the process until the handler has
/// read the dump, about 1.1 s here for `sh`. It starts with nothing blocked and
/// nothing ignored even when the IDE thread that spawned it blocks signals (some runtimes
/// block them in worker threads; the mask is inherited across fork and exec).
#[test]
fn pty_program_crashing_ends_promptly_with_clean_signal_state() {
    let sup = Supervisor::new();
    for (script, sig) in [
        ("kill -SEGV $$", libc::SIGSEGV),
        ("kill -ABRT $$", libc::SIGABRT),
        ("kill -BUS $$", libc::SIGBUS),
    ] {
        let mut pty = sup.spawn_pty(&sh(script), PtySize::default()).unwrap();
        let _out = Collector::new(pty.take_reader().unwrap());
        let t0 = std::time::Instant::now();
        let exit = pty.process_mut().wait_timeout(LONG).unwrap();
        assert_eq!(exit, Some(ExitInfo::Signal(sig)), "{script}");
        eprintln!("{script}: ended after {:?}", t0.elapsed());
        pty.stop(StopOptions::default()).unwrap();
    }

    #[cfg(target_os = "linux")]
    {
        // Spawn from a thread that blocks SIGTERM, SIGINT and SIGCHLD.
        let status = std::thread::spawn(move || {
            // SAFETY: changes only this thread's mask.
            unsafe {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                for s in [libc::SIGTERM, libc::SIGINT, libc::SIGCHLD] {
                    libc::sigaddset(&mut set, s);
                }
                libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            }
            let sup = Supervisor::new();
            let mut pty = sup
                .spawn_pty(
                    &CommandSpec::new("/bin/cat").arg("/proc/self/status"),
                    PtySize::default(),
                )
                .unwrap();
            let mut out = Collector::new(pty.take_reader().unwrap());
            out.wait_for("CapInh", LONG);
            let text = out.text();
            pty.stop(StopOptions::default()).unwrap();
            text
        })
        .join()
        .unwrap();
        for field in ["SigBlk:", "SigIgn:"] {
            let line = status
                .lines()
                .find(|l| l.starts_with(field))
                .unwrap_or_else(|| panic!("no {field} in {status}"));
            let mask = line[field.len()..].trim();
            assert!(
                mask.bytes().all(|b| b == b'0'),
                "a terminal program starts with {line}"
            );
        }
    }
}
