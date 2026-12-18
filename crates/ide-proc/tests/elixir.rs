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
