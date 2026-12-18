//! Owned-tree tests on Windows using `cmd`, `ping` and `powershell` stand-ins.
//!
//! `ping -n 100 127.0.0.1` is the "sleep": unlike `timeout`, it works with redirected stdin.
#![cfg(windows)]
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
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, IDLE_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

const LONG: Duration = Duration::from_secs(20);
const SLEEP: &str = "ping -n 100 127.0.0.1 >nul";

fn cmd(script: &str) -> CommandSpec {
    CommandSpec::new("cmd.exe").args(["/d", "/c", script])
}

fn alive(pid: u32) -> bool {
    // SAFETY: plain calls on a handle we close.
    unsafe {
        let h = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if h.is_null() {
            return false;
        }
        let running = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        CloseHandle(h);
        running
    }
}

fn kill(pid: u32) {
    // SAFETY: plain calls on a handle we close.
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !h.is_null() {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
}

/// Diagnostic description of a PID from a Toolhelp snapshot: name, parent, liveness.
fn describe(pid: u32) -> String {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let mut found = None;
    // SAFETY: plain calls; the snapshot handle is closed below.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap != INVALID_HANDLE_VALUE {
            let mut pe: PROCESSENTRY32W = std::mem::zeroed();
            pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut pe) != 0;
            while more {
                if pe.th32ProcessID == pid {
                    let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
                    found = Some((
                        String::from_utf16_lossy(&pe.szExeFile[..len]),
                        pe.th32ParentProcessID,
                    ));
                }
                more = Process32NextW(snap, &mut pe) != 0;
            }
            CloseHandle(snap);
        }
    }
    match found {
        Some((name, ppid)) => format!("{pid}={name}(parent {ppid}, alive {})", alive(pid)),
        None => format!("{pid}=<not in snapshot>(alive {})", alive(pid)),
    }
}

fn describe_all(pids: &[u32]) -> String {
    pids.iter()
        .map(|&p| describe(p))
        .collect::<Vec<_>>()
        .join(", ")
}

fn priority_class(pid: u32) -> u32 {
    // SAFETY: plain calls on a handle we close.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        assert!(!h.is_null());
        let c = GetPriorityClass(h);
        CloseHandle(h);
        c
    }
}

#[test]
fn grandchildren_are_stopped() {
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&cmd(&format!("start /b {SLEEP} & {SLEEP}")))
        .unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 3));
    let pids: Vec<u32> = p.live_processes().unwrap().iter().map(|i| i.pid).collect();
    let before = describe_all(&pids);
    let r = p
        .stop(StopOptions::with_grace(Duration::from_secs(2)))
        .unwrap();
    // Graceful if the test runner shares a console (CTRL_BREAK reaches the group),
    // otherwise forced; either way nothing may remain.
    assert_ne!(r.terminated_by, TerminatedBy::Exited, "{r:?}");
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(p.live_processes().unwrap().is_empty());
    for &pid in &pids {
        assert!(
            !alive(pid),
            "pid {pid} survived; root {}; before stop: {before}; now: {}; report: {r:?}",
            p.pid(),
            describe_all(&pids)
        );
    }
}

#[test]
fn zero_grace_is_forced() {
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&cmd(&format!("start /b {SLEEP} & {SLEEP}")))
        .unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 3));
    let r = p.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();
    assert_eq!(r.terminated_by, TerminatedBy::Forced, "{r:?}");
    assert!(r.remaining.is_empty(), "{r:?}");
    assert_eq!(r.exit, Some(ExitInfo::Code(1)));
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
    // When the test runner has no console to share, Windows starts a conhost.exe for the
    // child inside the job, and it outlives the child briefly: it must not count as owned.
    let sup = Supervisor::new();
    let mut p = sup.spawn(&cmd("exit 3")).unwrap();
    assert_eq!(p.wait().unwrap(), ExitInfo::Code(3));
    let live = p.live_processes().unwrap();
    let described = describe_all(&live.iter().map(|i| i.pid).collect::<Vec<_>>());
    let rec = sup.audit().records()[0].clone();
    let r = p.stop(StopOptions::default()).unwrap();
    assert_eq!(
        r.terminated_by,
        TerminatedBy::Exited,
        "root {}; live after wait: {live:?} = {described}; report: {r:?}",
        p.pid()
    );
    assert!(
        matches!(
            rec.state,
            JobState::Finished {
                terminated_by: TerminatedBy::Exited,
                ..
            }
        ),
        "wait() must record Exited: {rec:?}"
    );
}

#[test]
fn epmd_in_job_is_spared_and_survives_drop() {
    // erl.exe starts `epmd -daemon` without CREATE_BREAKAWAY_FROM_JOB, so epmd lands in the
    // job. Stand-in: a copy of ping.exe named epmd.exe, found through PATH. The script has
    // no quotes on purpose: std quotes an argument containing `"` as `\"`, which cmd.exe
    // does not understand.
    let dir = std::env::temp_dir().join(format!("ide-proc-epmd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sysdir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let epmd = dir.join("epmd.exe");
    std::fs::copy(format!(r"{sysdir}\System32\PING.EXE"), &epmd).unwrap();
    let path = format!("{};{}", dir.display(), std::env::var("PATH").unwrap());
    let script = format!("start /b epmd.exe -n 100 127.0.0.1 >nul & {SLEEP}");
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&cmd(&script).env("PATH", &path).cwd(&dir))
        .unwrap();
    assert!(
        eventually(LONG, || p.never_owned_processes().unwrap().len() == 1),
        "never owned: {:?}; owned: {:?}",
        p.never_owned_processes().unwrap(),
        p.live_processes().unwrap()
    );
    let epmd_pid = p.never_owned_processes().unwrap()[0].pid;
    assert!(
        p.live_processes()
            .unwrap()
            .iter()
            .all(|i| !i.name.eq_ignore_ascii_case("epmd.exe"))
    );

    let r = p
        .stop(StopOptions::with_grace(Duration::from_millis(500)))
        .unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert_eq!(r.spared.len(), 1, "{r:?}");
    assert!(alive(epmd_pid), "epmd must not be killed by stop");
    drop(p); // closes the job handle: KILL_ON_JOB_CLOSE must have been cleared
    std::thread::sleep(Duration::from_millis(200));
    assert!(alive(epmd_pid), "epmd must survive closing the job");
    kill(epmd_pid);
}

#[test]
fn drop_kills_the_tree() {
    let sup = Supervisor::new();
    let p = sup
        .spawn(&cmd(&format!("start /b {SLEEP} & {SLEEP}")))
        .unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 3));
    let pids: Vec<u32> = p.live_processes().unwrap().iter().map(|i| i.pid).collect();
    drop(p);
    for pid in pids {
        assert!(eventually(LONG, || !alive(pid)), "pid {pid} survived drop");
    }
}

#[test]
fn bare_names_resolve_bat_and_exe() {
    let sup = Supervisor::new();
    // `cmd` without extension resolves to cmd.exe through PATH.
    let mut p = sup
        .spawn(&CommandSpec::new("cmd").args(["/d", "/c", "exit 0"]))
        .unwrap();
    assert_eq!(p.wait().unwrap(), ExitInfo::Code(0));
    // A .bat found by bare name (std alone would not find it).
    let dir = std::env::temp_dir().join(format!("ide-proc-bat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("iridis-test-tool.bat"),
        "@echo off\r\necho tool:%1\r\n",
    )
    .unwrap();
    let path = format!("{};{}", dir.display(), std::env::var("PATH").unwrap());
    let mut p = sup
        .spawn(
            &CommandSpec::new("iridis-test-tool")
                .arg("x&y")
                .env("PATH", &path),
        )
        .unwrap();
    let mut out = String::new();
    p.take_stdout().unwrap().read_to_string(&mut out).unwrap();
    p.wait().unwrap();
    assert!(out.contains("tool:"), "{out}");
}

#[test]
fn audit_records_env_names_only() {
    let sup = Supervisor::new();
    let spec = cmd("echo %SECRET_TOKEN%")
        .env("SECRET_TOKEN", "hunter2")
        .env_remove("TEMP");
    let mut p = sup.spawn(&spec).unwrap();
    let mut out = String::new();
    p.take_stdout().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(out.trim(), "hunter2");
    p.wait().unwrap();
    let a = sup.audit();
    let r = &a.records()[0];
    assert_eq!(r.env_names, ["SECRET_TOKEN", "TEMP"]);
    assert!(!format!("{r:?}").contains("hunter2"));
}

#[test]
fn output_capture_is_bounded_with_marker() {
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&cmd("for /l %i in (1,1,2000) do @echo line%i").stderr(StdioMode::Null))
        .unwrap();
    let mut out = p.take_stdout().unwrap();
    let mut ring = OutputRing::new(1024);
    while ring.read_from(&mut out).unwrap() > 0 {}
    p.wait().unwrap();
    assert!(ring.view().truncated.is_some());
    let mut text = ring.view().head.to_vec();
    text.extend_from_slice(ring.view().tail);
    assert!(String::from_utf8_lossy(&text).contains("line2000"));
}

#[test]
fn pty_echo_resize_and_interrupt() {
    let sup = Supervisor::new();
    let mut pty = sup
        .spawn_pty(&CommandSpec::new("cmd.exe").arg("/d"), PtySize::default())
        .unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    let mut w = pty.writer().unwrap();
    w.write_all(b"set /a 40+2\r").unwrap();
    let at = out.wait_for("42", LONG);
    pty.resize(PtySize {
        rows: 40,
        cols: 120,
    })
    .unwrap();

    w.write_all(b"ping -n 100 127.0.0.1\r").unwrap();
    let at = out.wait_for_from(at, "127.0.0.1", LONG);
    std::thread::sleep(Duration::from_millis(1500));
    pty.interrupt().unwrap();
    w.write_all(b"set /a 1000+234\r").unwrap();
    out.wait_for_from(at, "1234", LONG);

    let r = pty
        .stop(StopOptions::with_grace(Duration::from_secs(5)))
        .unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
    assert!(pty.process().live_processes().unwrap().is_empty());
}

#[test]
fn pty_interrupt_ends_ping() {
    let sup = Supervisor::new();
    let spec = CommandSpec::new("ping").args(["-n", "100", "127.0.0.1"]);
    let mut pty = sup.spawn_pty(&spec, PtySize::default()).unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    out.wait_for("127.0.0.1", LONG);
    pty.interrupt().unwrap();
    let exit = pty.process_mut().wait_timeout(LONG).unwrap();
    assert!(exit.is_some(), "Ctrl+C should end ping");
    let r = pty.stop(StopOptions::default()).unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
}

#[test]
fn priority_lowered_and_restored() {
    // A child inherits BELOW_NORMAL or IDLE from its creator (CreateProcess docs), and CI
    // runners may run the test process below normal: the baseline is whatever the child
    // started with, and the lowered class is one strictly below it.
    // SAFETY: plain call on the pseudo-handle of this process.
    let own = unsafe { GetPriorityClass(GetCurrentProcess()) };
    let sup = Supervisor::new();
    let mut p = sup.spawn(&cmd(SLEEP)).unwrap();
    assert!(eventually(LONG, || p.live_processes().unwrap().len() >= 2));
    let base = priority_class(p.pid());
    let diag = format!("test process class {own:#x}, child class at start {base:#x}");
    let expected = match own {
        BELOW_NORMAL_PRIORITY_CLASS => Priority::Low,
        IDLE_PRIORITY_CLASS => Priority::Idle,
        _ => Priority::Normal,
    };
    assert_eq!(p.priority().unwrap(), expected, "{diag}");
    let (to, class) = if base == NORMAL_PRIORITY_CLASS {
        (Priority::Low, BELOW_NORMAL_PRIORITY_CLASS)
    } else {
        (Priority::Idle, IDLE_PRIORITY_CLASS)
    };
    p.lower_priority(to).unwrap();
    assert_eq!(p.priority().unwrap(), to, "{diag}");
    for i in p.live_processes().unwrap() {
        assert_eq!(priority_class(i.pid), class, "{i:?}; {diag}");
    }
    assert!(ide_proc::priority_restorable());
    p.restore_priority().unwrap();
    assert_eq!(priority_class(p.pid()), base, "{diag}");
    assert_eq!(p.priority().unwrap(), expected, "{diag}");
    p.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();
}
