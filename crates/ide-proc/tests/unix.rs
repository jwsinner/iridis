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
    // Stand-in for `epmd -daemon`: a grandchild that calls setsid() and leaves the tree.
    let dir = tempdir("daemon");
    let pidfile = dir.join("pid");
    let script = format!(
        "perl -MPOSIX -e 'POSIX::setsid() or die; open(F, \">{}\"); print F $$; close F; \
         exec \"sleep\", \"100\"' & wait",
        pidfile.display()
    );
    let sup = Supervisor::new();
    let mut p = sup.spawn(&sh(&script)).unwrap();
    assert!(eventually(LONG, || std::fs::read_to_string(&pidfile)
        .is_ok_and(|s| !s.is_empty())));
    let daemon: u32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(alive(daemon));
    assert!(p.live_processes().unwrap().iter().all(|i| i.pid != daemon));

    let r = p.stop(StopOptions::default()).unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(alive(daemon), "the detached process must not be killed");
    // Clean up the stand-in ourselves.
    // SAFETY: plain syscall on a PID we just read and checked.
    unsafe { libc::kill(daemon as libc::pid_t, libc::SIGKILL) };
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
    let script = format!(
        "perl -MPOSIX -e 'POSIX::setsid() or die; open(F, \">{}\"); print F $$; close F; \
         exec \"sleep\", \"100\"' & wait",
        pidfile.display()
    );
    let sup = Supervisor::new();
    let mut p = sup.spawn(&sh(&script)).unwrap();
    assert!(eventually(LONG, || std::fs::read_to_string(&pidfile)
        .is_ok_and(|s| !s.is_empty())));
    let child: u32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Not owned (it left the tree), but its priority follows the tree's.
    assert!(p.live_processes().unwrap().iter().all(|i| i.pid != child));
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
    p.stop(StopOptions::default()).unwrap();
    // SAFETY: test cleanup of the stand-in this test started (it is not owned).
    unsafe { libc::kill(child as libc::pid_t, libc::SIGKILL) };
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
