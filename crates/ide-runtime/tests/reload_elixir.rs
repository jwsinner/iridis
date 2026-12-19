//! C-10 against a real VM (gated): an `iex -S mix` session of a copy of `fixtures/otp` in a
//! PTY, Mix's compile events received by [`Listener`], the IEx output read by
//! `ide_mix::reload::OutputWatch`. The same VM (same OS pid) loads every change; nothing is
//! restarted. Run with:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test reload_elixir -- --ignored --nocapture
//! ```

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ide_mix::reload::{IexResult, OutputEvent, OutputWatch, RECOMPILE_INPUT};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain};
use ide_proc::{PtySize, StopOptions, Supervisor};
use ide_runtime::mix_events::{Listener, MixEvent, Received, build_keys};

const T: Duration = Duration::from_secs(120);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1")
        || std::env::var("IRIDIS_CELL").is_ok_and(|v| !v.is_empty());
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 (or IRIDIS_CELL) with Elixir on PATH");
    }
    on
}

fn toolchain(sup: &Supervisor) -> Toolchain {
    let mut req = Request::new(None, Trust::NoProject);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    tc
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if matches!(name.to_str(), Some("_build" | "deps" | ".expert")) {
            continue;
        }
        let dst = to.join(&name);
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

/// What the PTY reader saw.
enum Seen {
    Text(String),
    Event(OutputEvent),
}

struct Iex {
    pty: ide_proc::PtyProcess,
    writer: ide_proc::PtyWriter,
    out: mpsc::Receiver<Seen>,
    text: String,
}

impl Iex {
    fn send(&mut self, b: &[u8]) {
        self.writer.write_all(b).unwrap();
        self.writer.flush().unwrap();
    }

    /// Waits until the output contains `needle` (after what was consumed so far).
    fn wait_text(&mut self, needle: &str) {
        let t0 = Instant::now();
        while !self.text.contains(needle) {
            let left = T.saturating_sub(t0.elapsed());
            match self.out.recv_timeout(left) {
                Ok(Seen::Text(t)) => self.text.push_str(&t),
                Ok(Seen::Event(_)) => {}
                Err(_) => panic!("no {needle:?} in IEx output:\n{}", self.text),
            }
        }
        let i = self.text.find(needle).unwrap() + needle.len();
        self.text.drain(..i);
    }

    /// Waits for the next output event matching `f`.
    fn wait_event(&mut self, f: impl Fn(&OutputEvent) -> bool) -> OutputEvent {
        let t0 = Instant::now();
        loop {
            let left = T.saturating_sub(t0.elapsed());
            match self.out.recv_timeout(left) {
                Ok(Seen::Text(t)) => self.text.push_str(&t),
                Ok(Seen::Event(e)) if f(&e) => return e,
                Ok(Seen::Event(_)) => {}
                Err(_) => panic!("no matching output event; output:\n{}", self.text),
            }
        }
    }
}

/// The text without CSI/OSC sequences (IEx colours its results).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('[') => {
                for c in it.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                for c in it.by_ref() {
                    if c == '\x07' {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn start_iex(sup: &Supervisor, tc: &Toolchain, dir: &Path) -> Iex {
    let spec = tc
        .command(ToolKind::Iex)
        .unwrap()
        .args(["-S", "mix"])
        .cwd(dir)
        .env("MIX_ENV", "dev")
        .env("TERM", "xterm-256color");
    let mut pty = sup
        .spawn_pty(
            &spec,
            PtySize {
                rows: 40,
                cols: 160,
            },
        )
        .unwrap();
    let mut reader = pty.take_reader().unwrap();
    let mut replies = pty.writer().unwrap();
    let writer = pty.writer().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut watch = OutputWatch::default();
        let mut buf = [0u8; 8192];
        let mut events = Vec::new();
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let chunk = &buf[..n];
            // The line editor asks where the cursor is; answer as a terminal would.
            if chunk.windows(4).any(|w| w == b"\x1b[6n") {
                let _ = replies.write_all(b"\x1b[1;1R");
                let _ = replies.flush();
            }
            watch.feed(chunk, &mut events);
            let _ = tx.send(Seen::Text(strip_ansi(&String::from_utf8_lossy(chunk))));
            for e in events.drain(..) {
                let _ = tx.send(Seen::Event(e));
            }
        }
    });
    Iex {
        pty,
        writer,
        out: rx,
        text: String::new(),
    }
}

fn next_compile(
    rx: &mpsc::Receiver<Received>,
    timeout: Duration,
) -> Option<(Instant, u32, Vec<String>)> {
    let t0 = Instant::now();
    loop {
        let r = rx.recv_timeout(timeout.saturating_sub(t0.elapsed())).ok()?;
        if let MixEvent::ModulesCompiled(m) = r.event {
            let mut mods = m.changed.clone();
            mods.extend(m.added.iter().cloned());
            return Some((r.at, m.os_pid.unwrap_or(0), mods));
        }
    }
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn iex_recompile_is_seen_by_mix_events_and_output() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    eprintln!(
        "cell: Elixir {} / OTP {}",
        tc.versions.elixir.as_ref().unwrap(),
        tc.versions.otp.as_ref().unwrap().full
    );
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir: PathBuf =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("c10-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&repo.join("fixtures/otp"), &dir);
    let module = dir.join("lib/otp_lab/c10.ex");
    // Mix tells stale sources by modification time in whole seconds: every write here is
    // over a second after the previous compile, as a user's saves are.
    let write_module = |body: &str| {
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(
            &module,
            format!("defmodule OtpLab.C10 do\n  def v, do: {body}\nend\n"),
        )
        .unwrap();
    };
    write_module("1");

    let (tx, rx) = mpsc::channel();
    let keys = build_keys(&dir, "dev", None, None);
    let listener = Listener::start(&keys, move |r| {
        let _ = tx.send(r);
    })
    .unwrap();
    eprintln!("listening on {} ({:?})", listener.port(), listener.files());

    let mut iex = start_iex(&sup, &tc, &dir);
    let vm_pid = iex.pty.process().pid();
    iex.wait_text("iex(1)>");
    // The boot compile in this VM was announced too (the listener was up first).
    let (_, pid, mods) = next_compile(&rx, Duration::from_secs(5)).expect("boot compile event");
    assert_eq!(pid, vm_pid, "the IEx VM compiled at boot");
    assert!(mods.iter().any(|m| m == "Elixir.OtpLab.C10"), "{mods:?}");

    // 1. A change, then Recompile: the same VM compiles and loads it.
    iex.send(b"OtpLab.C10.v()\r");
    iex.wait_text("\n1\r");
    write_module("2");
    let sent = Instant::now();
    iex.send(RECOMPILE_INPUT);
    let (at, pid, mods) = next_compile(&rx, T).expect("compile event after recompile");
    let ok = iex.wait_event(|e| matches!(e, OutputEvent::Iex(_)));
    let ok_at = Instant::now();
    assert_eq!(ok, OutputEvent::Iex(IexResult::Ok));
    assert_eq!(pid, vm_pid, "compiled in the session's VM: no restart");
    assert_eq!(mods, vec!["Elixir.OtpLab.C10".to_owned()]);
    eprintln!(
        "recompile → compile event {:.1} ms, → `:ok` read {:.1} ms",
        (at - sent).as_secs_f64() * 1e3,
        (ok_at - sent).as_secs_f64() * 1e3
    );
    iex.send(b"OtpLab.C10.v()\r");
    iex.wait_text("\n2\r");
    assert!(
        iex.pty.process_mut().try_wait().unwrap().is_none(),
        "VM still running"
    );

    // 2. Nothing changed: `:noop`, no event.
    iex.send(RECOMPILE_INPUT);
    let r = iex.wait_event(|e| matches!(e, OutputEvent::Iex(_)));
    assert_eq!(r, OutputEvent::Iex(IexResult::Noop));
    assert!(next_compile(&rx, Duration::from_millis(500)).is_none());

    // 3. A compile error: the output says so (file named), `:error`, no event.
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(&module, "defmodule OtpLab.C10 do\n  def v, do: )\nend\n").unwrap();
    iex.send(RECOMPILE_INPUT);
    let e = iex.wait_event(|e| matches!(e, OutputEvent::CompileError { .. }));
    let OutputEvent::CompileError { file } = e else {
        unreachable!()
    };
    assert_eq!(file.as_deref(), Some("lib/otp_lab/c10.ex"));
    let r = iex.wait_event(|e| matches!(e, OutputEvent::Iex(_)));
    assert_eq!(r, OutputEvent::Iex(IexResult::Error));
    assert!(next_compile(&rx, Duration::from_millis(500)).is_none());
    // The VM is the same one; IEx purged the stale module before compiling, so it is not
    // loaded until the file compiles again.
    assert!(
        iex.pty.process_mut().try_wait().unwrap().is_none(),
        "VM still running"
    );

    // 4. A compile in another OS process (a terminal's `mix compile`) is announced with
    // that process's pid: not this session's load.
    write_module("3");
    let spec = tc
        .command(ToolKind::Mix)
        .unwrap()
        .arg("compile")
        .cwd(&dir)
        .env("MIX_ENV", "dev");
    let mut p = sup.spawn(&spec).unwrap();
    let other = p.pid();
    let _ = p.wait();
    let (_, pid, _) = next_compile(&rx, T).expect("event from the other compile");
    assert_ne!(pid, vm_pid);
    assert_eq!(pid, other);

    let _ = iex.pty.stop(StopOptions::default());
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}
