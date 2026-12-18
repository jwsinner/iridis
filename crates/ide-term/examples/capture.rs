//! Records what a program writes to a terminal, for the conformance tests
//! (`tests/captures/`).
//!
//! ```text
//! cargo run -p ide-term --example capture -- <out.bin> <rows> <cols> <steps> -- <program> [args…]
//! ```
//!
//! `<steps>` is a `;`-separated list: `w<ms>` waits, `s<text>` sends text (`\r`, `\e`,
//! `\n` and `\xHH` escapes). The program runs in a PTY with `TERM=xterm-256color`; its
//! queries (cursor position, device attributes) are answered by the emulator, as in the
//! IDE. The raw output is written to `<out.bin>`.

// HOT-OK: a recording tool, not a hot path.
#![allow(clippy::disallowed_types)]

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ide_proc::{CommandSpec, PtySize, StopOptions, Supervisor};
use ide_term::emu::{Emu, Size};

fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            match b[i + 1] {
                b'r' => out.push(b'\r'),
                b'n' => out.push(b'\n'),
                b'e' => out.push(0x1b),
                b'x' if i + 3 < b.len() => {
                    let h = std::str::from_utf8(&b[i + 2..i + 4]).unwrap();
                    out.push(u8::from_str_radix(h, 16).unwrap());
                    i += 2;
                }
                c => out.push(c),
            }
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sep = args
        .iter()
        .position(|a| a == "--")
        .expect("-- before the program");
    let (out, rows, cols, steps) = (
        &args[0],
        args[1].parse::<u16>().unwrap(),
        args[2].parse::<u16>().unwrap(),
        &args[3],
    );
    let prog = &args[sep + 1..];
    let spec = CommandSpec::new(&prog[0])
        .args(&prog[1..])
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("LANG", "C.UTF-8");
    let sup = Supervisor::new();
    let mut pty = sup.spawn_pty(&spec, PtySize { rows, cols }).unwrap();
    let mut reader = pty.take_reader().unwrap();
    let writer = Arc::new(Mutex::new(pty.writer().unwrap()));
    let rec = Arc::new(Mutex::new(Vec::<u8>::new()));
    let (r2, w2) = (rec.clone(), writer.clone());
    let t = std::thread::spawn(move || {
        let mut emu = Emu::new(Size::new(rows, cols), 1000);
        let mut buf = [0u8; 65536];
        let mut replies = Vec::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    r2.lock().unwrap().extend_from_slice(&buf[..n]);
                    emu.feed(&buf[..n]);
                    emu.take_replies(&mut replies);
                    if !replies.is_empty() {
                        let _ = w2.lock().unwrap().write_all(&replies);
                        replies.clear();
                    }
                }
            }
        }
    });
    for step in steps.split(';').filter(|s| !s.is_empty()) {
        match step.split_at(1) {
            ("w", ms) => std::thread::sleep(Duration::from_millis(ms.parse().unwrap())),
            ("s", text) => {
                writer.lock().unwrap().write_all(&unescape(text)).unwrap();
            }
            _ => panic!("bad step {step}"),
        }
    }
    let _ = pty.stop(StopOptions::with_grace(Duration::from_secs(2)));
    let _ = t.join();
    let bytes = rec.lock().unwrap().clone();
    std::fs::write(out, &bytes).unwrap();
    eprintln!("{} bytes", bytes.len());
}
