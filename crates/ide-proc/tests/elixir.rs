//! A-07 acceptance tests that need Erlang/Elixir on PATH.
//!
//! Ignored by default so CI without a BEAM toolchain stays green. To run:
//!
//! ```sh
//! # Linux/macOS (the Iridis dev toolchain, or any Elixir install on PATH)
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-proc --test elixir -- --ignored --nocapture
//! ```
//!
//! ```powershell
//! # Windows (erl.exe, epmd.exe and iex.bat on PATH)
//! $env:IRIDIS_ELIXIR_TESTS = "1"; cargo test -p ide-proc --test elixir -- --ignored --nocapture
//! ```
//!
//! The Phoenix test additionally needs `IRIDIS_PHOENIX_FIXTURE` pointing at the Phoenix
//! fixture (ticket A-03) with deps fetched and esbuild/tailwind installed.
// HOT-OK: test code, not a hot path.
#![allow(clippy::disallowed_macros, clippy::disallowed_types)]

mod common;

use std::io::Write;
use std::time::Duration;

use common::{Collector, eventually};
use ide_proc::{CommandSpec, PtySize, StopOptions, Supervisor};

const BOOT: Duration = Duration::from_secs(60);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with erl/iex/epmd on PATH");
    }
    on
}

/// True if an epmd answers on this machine. Runs `epmd -names` directly (test-only).
fn epmd_running() -> bool {
    std::process::Command::new("epmd")
        .arg("-names")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn epmd_names() -> String {
    std::process::Command::new("epmd")
        .arg("-names")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Spec §1.3: a named node starts `epmd`; stopping the node's owned tree leaves no owned
/// process behind and leaves `epmd` running. (On Unix `epmd -daemon` calls setsid and leaves
/// the tree; on Windows it stays in the job and is spared by name.)
#[test]
#[ignore = "needs Erlang on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn named_node_stop_spares_epmd() {
    if !enabled() {
        return;
    }
    let had_epmd = epmd_running();
    eprintln!(
        "epmd before test: {}",
        if had_epmd {
            "already running (start path not exercised)"
        } else {
            "not running"
        }
    );
    let node = format!("iridis_a07_{}", std::process::id());
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&CommandSpec::new("erl").args(["-sname", &node, "-noshell"]))
        .unwrap();
    assert!(
        eventually(BOOT, || epmd_names().contains(&node)),
        "node never registered with epmd"
    );
    let live = p.live_processes().unwrap();
    eprintln!("owned before stop: {live:?}");
    eprintln!(
        "never-owned in tree: {:?}",
        p.never_owned_processes().unwrap()
    );
    assert!(live.iter().all(|i| !i.name.starts_with("epmd")));

    let r = p.stop(StopOptions::default()).unwrap();
    eprintln!("stop report: {r:?}");
    assert!(r.remaining.is_empty(), "owned processes leaked: {r:?}");
    assert!(p.live_processes().unwrap().is_empty());
    #[cfg(unix)]
    assert_eq!(
        r.terminated_by,
        ide_proc::TerminatedBy::Graceful,
        "the BEAM stops on SIGTERM"
    );
    assert!(epmd_running(), "epmd must survive the stop");
    assert!(
        eventually(Duration::from_secs(10), || !epmd_names().contains(&node)),
        "node still registered after stop"
    );
    // epmd is left running on purpose: it is shared across sessions.
}

/// A-07: Ctrl+C in a PTY-hosted `iex` reaches the BEAM break handler.
#[test]
#[ignore = "needs Elixir on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn iex_ctrl_c_reaches_break_handler() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let spec = CommandSpec::new("iex").env("TERM", "xterm-256color");
    let mut pty = sup
        .spawn_pty(
            &spec,
            PtySize {
                rows: 30,
                cols: 100,
            },
        )
        .unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    let mut w = pty.writer().unwrap();
    let at = out.wait_for("iex(1)>", BOOT);

    // The session is live: evaluate something.
    w.write_all(b"40 + 2\r").unwrap();
    let at = out.wait_for_from(at, "42", BOOT);

    pty.interrupt().unwrap();
    let at = out.wait_for_from(at, "BREAK:", Duration::from_secs(15));
    eprintln!(
        "break menu reached:\n{}",
        String::from_utf8_lossy(&out.seen[at.saturating_sub(200)..])
    );

    // (a)bort from the break menu ends the VM.
    w.write_all(b"a\r").unwrap();
    let exited = pty
        .process_mut()
        .wait_timeout(Duration::from_secs(15))
        .unwrap();
    assert!(
        exited.is_some(),
        "abort from the break menu should end the VM"
    );
    let r = pty.stop(StopOptions::default()).unwrap();
    assert!(r.remaining.is_empty(), "{r:?}");
}

/// A-07: `iex --sname x -S mix phx.server` on the Phoenix fixture, with esbuild/tailwind
/// watchers; stop it; no owned processes remain and epmd is still running.
/// Deferred until the Phoenix fixture exists (A-03): set IRIDIS_PHOENIX_FIXTURE to run.
#[test]
#[ignore = "needs Elixir, IRIDIS_ELIXIR_TESTS=1 and IRIDIS_PHOENIX_FIXTURE"]
fn phoenix_server_with_watchers_leaves_no_owned_processes() {
    if !enabled() {
        return;
    }
    let Some(fixture) = std::env::var_os("IRIDIS_PHOENIX_FIXTURE") else {
        eprintln!("skipped: set IRIDIS_PHOENIX_FIXTURE to the Phoenix fixture directory");
        return;
    };
    let node = format!("iridis_phx_{}", std::process::id());
    let sup = Supervisor::new();
    let spec = CommandSpec::new("iex")
        .args(["--sname", &node, "-S", "mix", "phx.server"])
        .cwd(&fixture)
        .env("TERM", "xterm-256color")
        .env("MIX_ENV", "dev");
    let mut pty = sup.spawn_pty(&spec, PtySize::default()).unwrap();
    let mut out = Collector::new(pty.take_reader().unwrap());
    out.wait_for("iex(", Duration::from_secs(300));
    // Watchers start alongside the endpoint.
    assert!(
        eventually(BOOT, || {
            let names: Vec<String> = pty
                .process()
                .live_processes()
                .unwrap()
                .into_iter()
                .map(|i| i.name.to_ascii_lowercase())
                .collect();
            names.iter().any(|n| n.contains("esbuild"))
                && names.iter().any(|n| n.contains("tailwind"))
        }),
        "watchers not seen: {:?}",
        pty.process().live_processes().unwrap()
    );
    let r = pty.stop(StopOptions::default()).unwrap();
    eprintln!("stop report: {r:?}");
    assert!(r.remaining.is_empty(), "owned processes leaked: {r:?}");
    assert!(epmd_running(), "epmd must survive the stop");
}

/// A port program that ignores SIGTERM, SIGHUP and its stdin closing, as a shell script for
/// `/bin/sh` (read by the shell, never executed itself, so no ETXTBSY race; see
/// `tests/unix.rs`). Its first argument is the file that receives its PID.
#[cfg(unix)]
fn stubborn_port(dir: &std::path::Path) -> std::path::PathBuf {
    let script = dir.join("port.sh");
    std::fs::write(
        &script,
        "trap '' TERM HUP\necho $$ > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"\nexec sleep 100\n",
    )
    .unwrap();
    script
}

/// `erl` that opens `port` as a port program (through `erl_child_setup`, which calls
/// `setsid` for it) and then idles.
#[cfg(unix)]
fn erl_with_port(port: &std::path::Path, pidfile: &std::path::Path, extra: &[&str]) -> CommandSpec {
    let eval = format!(
        "open_port({{spawn_executable, \"/bin/sh\"}}, [{{args, [\"{}\", \"{}\"]}}]), \
         receive after infinity -> ok end.",
        port.display(),
        pidfile.display()
    );
    CommandSpec::new("erl")
        .args(extra.iter().copied())
        .args(["-noshell", "-eval", &eval])
}

#[cfg(unix)]
fn read_pid(path: &std::path::Path) -> u32 {
    let mut pid = None;
    assert!(
        eventually(BOOT, || {
            pid = std::fs::read_to_string(path)
                .ok()
                .and_then(|s| s.trim().parse().ok());
            pid.is_some()
        }),
        "no PID in {}",
        path.display()
    );
    pid.unwrap()
}

/// Exists and is not a zombie (the zombie check is Linux-only).
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks existence.
    let exists = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    #[cfg(target_os = "linux")]
    if exists {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let state = stat
            .rsplit_once(')')
            .and_then(|(_, r)| r.trim_start().chars().next());
        return !matches!(state, Some('Z') | Some('X') | None);
    }
    exists
}

/// Parent PID of `pid` (Linux `/proc`, macOS `ps`).
#[cfg(unix)]
fn ppid(pid: u32) -> Option<u32> {
    let out = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

#[cfg(unix)]
fn scratch(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("ide-proc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// SIGKILL on drop to processes this test started, so a failing assertion leaks nothing.
#[cfg(unix)]
struct KillOnDrop(Vec<u32>);

#[cfg(unix)]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for &pid in &self.0 {
            if alive(pid) {
                // SAFETY: plain syscall on a PID this test started.
                unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            }
        }
    }
}

/// ADR 0210, with a real BEAM: `erl_child_setup` calls `setsid` for every port program, so
/// a port that ignores SIGTERM and its stdin closing leaves the node's process group and,
/// once the node exits, its ancestry too. Stopping the node must still kill it.
#[cfg(unix)]
#[test]
#[ignore = "needs Erlang on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn port_program_ignoring_eof_is_stopped_with_its_node() {
    if !enabled() {
        return;
    }
    let dir = scratch("beam-port");
    let pidfile = dir.join("port.pid");
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&erl_with_port(&stubborn_port(&dir), &pidfile, &[]))
        .unwrap();
    let port = read_pid(&pidfile);
    let setup = ppid(port).unwrap();
    let _cleanup = KillOnDrop(vec![port, setup]);
    let live = p.live_processes().unwrap();
    eprintln!("owned before stop: {live:?}");
    assert!(
        live.iter().any(|i| i.pid == port) && live.iter().any(|i| i.pid == setup),
        "erl_child_setup ({setup}) and the port ({port}) are owned: {live:?}"
    );
    let r = p
        .stop(StopOptions::with_grace(Duration::from_secs(3)))
        .unwrap();
    eprintln!("stop report: {r:?}");
    assert!(r.remaining.is_empty(), "owned processes leaked: {r:?}");
    assert!(!alive(port), "the port program outlived its node");
    assert!(!alive(setup), "erl_child_setup outlived its node");
}

/// Child half of `ide_crash_with_a_beam_leaves_no_owned_process`: plays the IDE with a
/// named node (so `epmd -daemon` runs) that has a stubborn port program, then waits to be
/// killed. Does nothing unless started by that test.
#[cfg(unix)]
#[test]
#[ignore = "helper process for ide_crash_with_a_beam_leaves_no_owned_process"]
fn beam_crash_helper() {
    let Some(dir) = std::env::var_os("IRIDIS_PROC_BEAM_CRASH_HELPER") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let node = format!("iridis_crash_{}", std::process::id());
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(&erl_with_port(
            &stubborn_port(&dir),
            &dir.join("port.pid"),
            &["-sname", &node],
        ))
        .unwrap();
    read_pid(&dir.join("port.pid"));
    assert!(eventually(BOOT, || epmd_names().contains(&node)));
    p.refresh_processes().unwrap();
    std::fs::write(dir.join("beam.pid"), p.pid().to_string()).unwrap();
    std::fs::write(
        dir.join("ready"),
        ide_proc::crash_cleanup_active().to_string(),
    )
    .unwrap();
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Gate A gap (ADR 0004, ADR 0211) with a real BEAM: kill -9 of the IDE takes down the node,
/// its `erl_child_setup` and a port program that ignores SIGTERM and EOF; `epmd` survives.
#[cfg(unix)]
#[test]
#[ignore = "needs Erlang on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn ide_crash_with_a_beam_leaves_no_owned_process() {
    if !enabled() {
        return;
    }
    let dir = scratch("beam-crash");
    let mut helper = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "beam_crash_helper", "--ignored", "--nocapture"])
        .env("IRIDIS_PROC_BEAM_CRASH_HELPER", &dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut cleanup = KillOnDrop(vec![helper.id()]);
    let ready = dir.join("ready");
    if !eventually(BOOT, || {
        std::fs::read_to_string(&ready).is_ok_and(|s| !s.is_empty())
    }) {
        let _ = helper.kill();
        let _ = helper.wait();
        panic!("BEAM crash helper never got ready");
    }
    assert_eq!(std::fs::read_to_string(&ready).unwrap(), "true");
    let (beam, port) = (
        read_pid(&dir.join("beam.pid")),
        read_pid(&dir.join("port.pid")),
    );
    let setup = ppid(port).unwrap();
    cleanup.0.extend([beam, port, setup]);
    assert!(alive(beam) && alive(port) && alive(setup));
    assert!(epmd_running());

    let t0 = std::time::Instant::now();
    helper.kill().unwrap();
    helper.wait().unwrap();
    let gone = eventually(Duration::from_secs(10), || {
        !alive(beam) && !alive(port) && !alive(setup)
    });
    let elapsed = t0.elapsed();
    assert!(
        gone,
        "survived the IDE crash: beam {} erl_child_setup {} port {}",
        alive(beam),
        alive(setup),
        alive(port)
    );
    eprintln!("note: BEAM tree gone {elapsed:?} after kill -9 of the supervisor");
    assert!(epmd_running(), "epmd must survive the IDE crash");
}

/// Batch M (stdin in pipe-mode runs): a program started with the default spec that reads
/// its standard input (as `IO.gets` in a run configuration, or a Mix task prompting) reads
/// end of file at once and goes on, instead of waiting forever for input no one can type.
#[test]
#[ignore = "needs Elixir on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn a_pipe_mode_program_reading_stdin_sees_end_of_file_and_finishes() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let mut p = sup
        .spawn(
            &CommandSpec::new(if cfg!(windows) {
                "elixir.bat"
            } else {
                "elixir"
            })
            .args([
                "-e",
                r#"IO.puts("read: " <> inspect(IO.gets("name? "))); IO.puts("after")"#,
            ]),
        )
        .unwrap();
    let mut out = Collector::new(p.take_stdout().unwrap());
    out.wait_for("after", BOOT);
    assert!(out.text().contains("read: :eof"), "{}", out.text());
    let exit = p.wait_timeout(BOOT).unwrap();
    assert!(
        matches!(exit, Some(ide_proc::ExitInfo::Code(0))),
        "{exit:?}"
    );
}
